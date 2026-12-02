//! Côté A : envoi d'une demande, composition de l'ami et attente de sa décision.

use std::time::{Duration, Instant};

use core_lib::types::{Error, Friend, Result, TrustLevel, VerifyCode};
use iroh::endpoint::{Connection, RecvStream, SendStream};
use iroh::{EndpointAddr, EndpointId};
use tokio::sync::oneshot;

use super::service::FriendService;
use super::state::{OutGuard, Outgoing};
use super::wire::{check_header, closed_with, commitment, decode, random32, read_frame, session_id, write_frame, Body};
use super::{
    net, FriendEvent, ALPN, CANCELLED, CROSSED, CROSSED_MSG, DIAL_CHECK, DIAL_PAUSE, DIAL_PAUSE_MAX, STALE_CODE_MSG,
    TOKEN_REFUSED, UNREACHABLE_MSG,
};
use crate::friend_code;
use crate::util::{lock, now_secs};
use crate::verify_code::verify_code;

impl FriendService {
    /// Envoie une demande au pair du code ami. Renvoie le code de vérification à comparer à l'oral ;
    /// la décision de l'autre côté est attendue en tâche de fond (`Accepted` / `Refused`).
    pub async fn send_request(&self, code: &str) -> Result<VerifyCode> {
        let sh = &self.shared;
        let payload = friend_code::parse(code)?;
        let peer_bytes = payload.public_key;
        if peer_bytes == sh.me {
            return Err(Error::Invalid("on ne peut pas s'ajouter soi-même".into()));
        }
        let peer = hex::encode(peer_bytes);
        if sh.db.is_friend(&peer)? {
            return Err(Error::Invalid("déjà ami".into()));
        }
        let guard = self.reserve_outgoing(&peer)?;
        let out_id = guard.id;
        let (conn, send, recv, session, code) = self.open_session(peer_bytes, payload.token, &peer, out_id).await?;
        let cancel_rx = self.arm_cancel(&peer, out_id, &conn)?;
        self.spawn_decision_wait(guard, conn, (send, recv), cancel_rx, peer_bytes, session);
        Ok(code)
    }

    /// Réserve la demande sortante vers `peer` (une seule à la fois) ; la garde la retire à sa fin.
    fn reserve_outgoing(&self, peer: &str) -> Result<OutGuard> {
        let sh = &self.shared;
        let out_id = {
            let mut st = lock(&sh.state);
            if st.outgoing.contains_key(peer) {
                return Err(Error::Invalid("une demande est déjà en cours pour ce pair".into()));
            }
            st.next_out += 1;
            let id = st.next_out;
            st.outgoing.insert(peer.to_string(), Outgoing { id, ..Outgoing::default() });
            id
        };
        Ok(OutGuard { shared: sh.clone(), peer: peer.to_string(), id: out_id })
    }

    /// Compose l'ami puis mène la poignée de main (REQUEST, COMMIT, REVEAL, REVEAL) ; renvoie la connexion, ses
    /// flux, la session et le code de vérification.
    async fn open_session(
        &self,
        peer_bytes: [u8; 32],
        token: friend_code::Token,
        peer: &str,
        out_id: u64,
    ) -> Result<(Connection, SendStream, RecvStream, [u8; 32], VerifyCode)> {
        let sh = &self.shared;
        let id = EndpointId::from_bytes(&peer_bytes).map_err(|_| Error::Invalid("clé publique invalide".into()))?;
        // Le code ne porte que la clé : les adresses viennent de la découverte de l'endpoint (DHT) ou de la mémoire.
        let addr = EndpointAddr::new(id);

        let t = sh.cfg.io_timeout;
        let conn = self.dial(addr, peer, out_id).await?;
        let (mut send, mut recv) = tokio::time::timeout(t, conn.open_bi())
            .await
            .map_err(|_| Error::Network("délai dépassé".into()))?
            .map_err(net)?;

        let nonce_a = random32();
        let commit_a = commitment(&sh.me, &nonce_a);
        let first = async {
            write_frame(&mut send, &sh.sign(peer_bytes, Body::Request { name: sh.my_name(), commit: commit_a, token }))
                .await?;
            read_frame(&mut recv, t).await
        }
        .await;
        let frame = match first {
            Ok(f) => f,
            // L'hôte a fermé avec le code « jeton périmé » : message clair plutôt qu'une erreur réseau.
            Err(e) => return Err(self.handshake_error(&conn, peer, out_id, e).await),
        };
        let m = decode(&frame)?;
        check_header(&m, Some(&peer_bytes), &sh.me)?;
        let Body::Commit { commit_a: echoed, commit_b } = m.body else {
            return Err(Error::Invalid("COMMIT attendu".into()));
        };
        if echoed != commit_a {
            return Err(Error::Auth("engagement non reconnu".into()));
        }
        let session = session_id(&commit_a, &commit_b);
        // Les deux engagements sont échangés : on peut révéler.
        write_frame(&mut send, &sh.sign(peer_bytes, Body::Reveal { session, nonce: nonce_a })).await?;

        let m = decode(&read_frame(&mut recv, t).await?)?;
        check_header(&m, Some(&peer_bytes), &sh.me)?;
        let Body::Reveal { session: s2, nonce: nonce_b } = m.body else {
            return Err(Error::Invalid("REVEAL attendu".into()));
        };
        if s2 != session {
            return Err(Error::Auth("session inconnue".into()));
        }
        let actual = commitment(&peer_bytes, &nonce_b);
        if actual != commit_b {
            return Err(Error::Integrity { expected: hex::encode(commit_b), actual: hex::encode(actual) });
        }
        let code = verify_code(&sh.me, &peer_bytes, &nonce_a, &nonce_b);
        Ok((conn, send, recv, session, code))
    }

    /// L'attente de la décision peut être annulée (`cancel_request`). Si la demande a déjà été remplacée ou
    /// annulée entre-temps, on s'arrête là.
    fn arm_cancel(&self, peer: &str, out_id: u64, conn: &Connection) -> Result<oneshot::Receiver<()>> {
        let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
        let mut st = lock(&self.shared.state);
        match st.outgoing.get_mut(peer) {
            Some(o) if o.id == out_id && o.superseded => {
                conn.close(CANCELLED.into(), b"annulee");
                return Err(Error::Other(CROSSED_MSG.into()));
            }
            Some(o) if o.id == out_id => o.cancel = Some(cancel_tx),
            _ => return Err(Error::Other("Demande annulée.".into())),
        }
        Ok(cancel_rx)
    }

    /// Attend en tâche de fond la décision de l'ami (ou l'annulation) et l'applique ; `guard` retire la demande à la fin.
    fn spawn_decision_wait(
        &self,
        guard: OutGuard,
        conn: Connection,
        streams: (SendStream, RecvStream),
        mut cancel_rx: oneshot::Receiver<()>,
        peer_bytes: [u8; 32],
        session: [u8; 32],
    ) {
        let (mut send, mut recv) = streams;
        let out_id = guard.id;
        let shared = self.shared.clone();
        tokio::spawn(async move {
            let _guard = guard;
            let wait = shared.cfg.decision_ttl + shared.cfg.io_timeout;
            let mut cancelled = false;
            let result: Result<()> = async {
                let frame = tokio::select! {
                    r = read_frame(&mut recv, wait) => r?,
                    _ = &mut cancel_rx => {
                        cancelled = true;
                        return Ok(());
                    }
                };
                let m = decode(&frame)?;
                check_header(&m, Some(&peer_bytes), &shared.me)?;
                let Body::Decision { session: s3, accept, name } = m.body else {
                    return Err(Error::Invalid("DECISION attendue".into()));
                };
                if s3 != session {
                    return Err(Error::Auth("session inconnue".into()));
                }
                if accept {
                    let friend = Friend {
                        public_key: hex::encode(peer_bytes),
                        name,
                        trust: TrustLevel::Ask,
                        added_at: now_secs() as i64,
                    };
                    shared.db.add_friend(&friend)?;
                    (shared.sink)(FriendEvent::Accepted(friend));
                } else {
                    (shared.sink)(FriendEvent::Refused(hex::encode(peer_bytes)));
                }
                Ok(())
            }
            .await;
            if let Err(e) = result {
                tracing::debug!("décision d'ami non appliquée : {e}");
                (shared.sink)(FriendEvent::Expired(hex::encode(peer_bytes)));
            }
            if cancelled {
                // Flux et connexion fermés sans décision : chez l'ami, la demande disparaît (`RequestRemoved`).
                conn.close(CANCELLED.into(), b"annulee");
                // Cédée à la demande croisée de l'ami (rare : les deux connexions avaient abouti) : l'interface, qui
                // attendait une réponse, est prévenue ; la demande de l'ami s'affiche à côté.
                if lock(&shared.state)
                    .outgoing
                    .get(&hex::encode(peer_bytes))
                    .is_some_and(|o| o.id == out_id && o.superseded)
                {
                    (shared.sink)(FriendEvent::Expired(hex::encode(peer_bytes)));
                }
            } else {
                let _ = send.finish();
                conn.close(0u32.into(), b"ok");
            }
        });
    }

    /// Compose l'ami jusqu'à le joindre, pendant `dial_window` : son adresse peut tarder à venir de la DHT, et un pare-feu
    /// fermé s'ouvre dès que l'ami nous compose à son tour (demandes croisées). S'arrête si la demande est annulée ou
    /// si celle de l'ami, arrivée entre-temps, est gardée.
    async fn dial(&self, addr: EndpointAddr, peer: &str, out_id: u64) -> Result<Connection> {
        let sh = &self.shared;
        let deadline = Instant::now() + sh.cfg.dial_window;
        let mut pause = DIAL_PAUSE;
        loop {
            self.still_dialing(peer, out_id)?;
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Error::Other(UNREACHABLE_MSG.into()));
            }
            let attempt = tokio::time::timeout(sh.cfg.io_timeout.min(left), self.endpoint.connect(addr.clone(), ALPN));
            tokio::pin!(attempt);
            // Une annulation (ou la demande croisée de l'ami) arrête la tentative en cours sans attendre son délai.
            let outcome = loop {
                tokio::select! {
                    r = &mut attempt => break r,
                    () = tokio::time::sleep(DIAL_CHECK) => self.still_dialing(peer, out_id)?,
                }
            };
            match outcome {
                Ok(Ok(conn)) => {
                    let mut st = lock(&sh.state);
                    return match st.outgoing.get_mut(peer) {
                        Some(o) if o.id == out_id && !o.superseded => {
                            o.connected = true;
                            Ok(conn)
                        }
                        Some(o) if o.id == out_id => Err(Error::Other(CROSSED_MSG.into())),
                        _ => Err(Error::Other("Demande annulée.".into())),
                    };
                }
                Ok(Err(e)) => tracing::debug!("ami pas encore joignable : {e}"),
                Err(_) => tracing::debug!("ami pas encore joignable : délai de connexion"),
            }
            self.pause(pause.min(deadline.saturating_duration_since(Instant::now())), peer, out_id).await?;
            pause = (pause * 2).min(DIAL_PAUSE_MAX);
        }
    }

    /// Attend `d` entre deux tentatives, en s'arrêtant dès que la demande n'est plus à composer.
    async fn pause(&self, d: Duration, peer: &str, out_id: u64) -> Result<()> {
        let until = Instant::now() + d;
        while Instant::now() < until {
            tokio::time::sleep(DIAL_CHECK.min(until.saturating_duration_since(Instant::now()))).await;
            self.still_dialing(peer, out_id)?;
        }
        Ok(())
    }

    /// Erreur si la demande n'est plus à composer : annulée, remplacée, ou cédée à la demande croisée de l'ami.
    fn still_dialing(&self, peer: &str, out_id: u64) -> Result<()> {
        match lock(&self.shared.state).outgoing.get(peer) {
            Some(o) if o.id == out_id && o.superseded => Err(Error::Other(CROSSED_MSG.into())),
            Some(o) if o.id == out_id => Ok(()),
            _ => Err(Error::Other("Demande annulée.".into())),
        }
    }

    /// Message d'un échec de poignée de main : jeton refusé, demande croisée gardée chez l'ami, ou erreur brute.
    async fn handshake_error(&self, conn: &Connection, peer: &str, out_id: u64, e: Error) -> Error {
        if closed_with(conn, TOKEN_REFUSED).await {
            return Error::Other(STALE_CODE_MSG.into());
        }
        let superseded = lock(&self.shared.state).outgoing.get(peer).is_some_and(|o| o.id == out_id && o.superseded);
        if superseded || closed_with(conn, CROSSED).await {
            return Error::Other(CROSSED_MSG.into());
        }
        e
    }
}
