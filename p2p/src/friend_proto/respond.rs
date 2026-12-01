//! Côté B : traitement d'une demande entrante (contrôles, poignée de main, décision) et gestionnaire du protocole.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use core_lib::types::{Error, FriendRequest, Result};
use iroh::endpoint::{Connection, RecvStream, SendStream};
use iroh::protocol::{AcceptError, ProtocolHandler};
use iroh::EndpointAddr;
use tokio::sync::{oneshot, OwnedSemaphorePermit};

use super::state::{Admission, Decision, Shared};
use super::wire::{check_header, commitment, decode, encode, random32, read_frame, session_id, write_frame, Body, Msg};
use super::{FriendEvent, CROSSED, CROSSED_REASON, MAX_SEEN, MAX_SKEW_SECS, TOKEN_REFUSED, TOKEN_REFUSED_REASON};
use crate::friend_code;
use crate::friend_crossing::{crossing, Crossing};
use crate::friends_db::Direction;
use crate::presence::observed_addr;
use crate::util::{lock, now_secs};
use crate::verify_code::verify_code;

impl Shared {
    pub(super) fn my_name(&self) -> String {
        lock(&self.name).clone()
    }

    pub(super) fn sign(&self, to: [u8; 32], body: Body) -> Vec<u8> {
        encode(&Msg { from: self.me, to, ts: now_secs(), body }, &self.identity)
    }

    /// Contrôles anti-spam, puis réservation. Appelé uniquement après vérification de signature.
    pub(super) fn admit(self: &Arc<Self>, peer: &str, commit: &[u8; 32]) -> Result<Admission> {
        let stored = self.db.request_count()?;
        let mut st = lock(&self.state);
        let now = Instant::now();
        st.seen.retain(|_, t| now.duration_since(*t) < Duration::from_secs(2 * MAX_SKEW_SECS));
        if st.seen.contains_key(commit) {
            return Err(Error::Auth("rejeu".into()));
        }
        if st.seen.len() >= MAX_SEEN
            || stored >= self.cfg.max_stored_requests
            || st.active.len() >= self.cfg.max_pending_total
            || st.active.contains(peer)
        {
            return Err(Error::Other("limite atteinte".into()));
        }
        let window = self.cfg.rate_window;
        st.attempts.retain(|_, q| {
            q.retain(|t| now.duration_since(*t) < window);
            !q.is_empty()
        });
        let q = st.attempts.entry(peer.to_string()).or_default();
        if q.len() >= self.cfg.max_requests_per_peer {
            return Err(Error::Other("limite par pair atteinte".into()));
        }
        q.push_back(now);
        st.seen.insert(*commit, now);
        st.active.insert(peer.to_string());
        Ok(Admission { shared: self.clone(), peer: peer.to_string() })
    }

    /// Côté B : une connexion entrante complète.
    ///
    /// `permit` est le créneau de poignée de main : il est rendu dès que notre REVEAL est écrit, avant
    /// l'attente de la décision (600 s), pour que la demande en attente ne bloque pas les suivantes.
    pub(super) async fn respond(
        self: &Arc<Self>,
        conn: &Connection,
        send: &mut SendStream,
        recv: &mut RecvStream,
        permit: OwnedSemaphorePermit,
    ) -> Result<()> {
        let (m1, peer, adm) = self.read_request(conn, recv).await?;
        let (name, commit_a, _) = request_parts(&m1)?;
        let (session, nonce_a, nonce_b) = self.exchange_commitments(send, recv, &m1, commit_a).await?;
        // Poignée de main terminée : la suite (SQLite, attente de décision) ne coûte plus de CPU de handshake.
        drop(permit);
        if !self.yield_to_incoming(&peer, &m1.from) {
            conn.close(CROSSED.into(), CROSSED_REASON);
            return Err(Error::Other("demandes croisées : la nôtre est gardée".into()));
        }

        let (rx, observed) = self.register_request(conn, &peer, name, &m1.from, &nonce_b, &nonce_a)?;
        let Some(d) = self.await_decision(rx, recv).await else {
            self.drop_undecided(&peer);
            drop(adm);
            return Ok(());
        };
        let msg = self.sign(m1.from, Body::Decision { session, accept: d.accept, name: self.my_name() });
        if d.accept {
            let sink = lock(&self.addr_sink).clone();
            if let Some(s) = sink {
                s(observed);
            }
        }
        let written = write_frame(send, &msg).await;
        let _ = send.finish();
        // Décision écrite : le pair n'est plus « actif », il peut redemander tout de suite (sinon son renvoi après un refus
        // échouerait pendant l'attente de fermeture ci-dessous).
        drop(adm);
        self.close_after_decision(conn, &peer, written, d.reply).await;
        Ok(())
    }

    /// Lit la REQUEST puis applique les contrôles avant tout effet de bord : signature, ami déjà accepté, jeton du
    /// code ami, demande croisée, anti-spam (`admit`).
    async fn read_request(
        self: &Arc<Self>,
        conn: &Connection,
        recv: &mut RecvStream,
    ) -> Result<(Msg, String, Admission)> {
        let t = self.cfg.io_timeout;
        let m1 = decode(&read_frame(recv, t).await?)?;
        let (_, commit_a, token) = request_parts(&m1)?;
        check_header(&m1, Some(conn.remote_id().as_bytes()), &self.me)?;
        if m1.from == self.me {
            return Err(Error::Invalid("demande à soi-même".into()));
        }
        let peer = hex::encode(m1.from);
        if self.db.is_friend(&peer)? {
            return Err(Error::Invalid("déjà ami".into()));
        }
        // Nouvelle demande : le jeton doit être le courant, vérifié avant `admit` (un refus ne consomme ni
        // quota ni entrée « vu »). Absent ou périmé : fermeture applicative lisible par le demandeur.
        if !token.is_some_and(|t| friend_code::token_eq(t, &lock(&self.token))) {
            conn.close(TOKEN_REFUSED.into(), TOKEN_REFUSED_REASON);
            return Err(Error::Auth("jeton du code ami absent ou périmé".into()));
        }
        // Demande croisée (voir `friend_crossing`) : refus immédiat si la nôtre est gardée ; sinon la nôtre ne cède
        // qu'une fois celle-ci admise et sa poignée de main faite (dans `respond`), jamais pour une demande qui échoue.
        if self.crossing_for(&peer, &m1.from) == Crossing::KeepMine {
            conn.close(CROSSED.into(), CROSSED_REASON);
            return Err(Error::Other("demandes croisées : la nôtre est gardée".into()));
        }
        let adm = self.admit(&peer, commit_a)?;
        Ok((m1, peer, adm))
    }

    /// COMMIT puis REVEAL : renvoie la session et les deux nonces (A, B) une fois l'engagement de A vérifié.
    async fn exchange_commitments(
        &self,
        send: &mut SendStream,
        recv: &mut RecvStream,
        m1: &Msg,
        commit_a: &[u8; 32],
    ) -> Result<([u8; 32], [u8; 32], [u8; 32])> {
        let t = self.cfg.io_timeout;
        let nonce_b = random32();
        let commit_b = commitment(&self.me, &nonce_b);
        let session = session_id(commit_a, &commit_b);
        let reply = self.sign(m1.from, Body::Commit { commit_a: *commit_a, commit_b });
        write_frame(send, &reply).await?;

        let m2 = decode(&read_frame(recv, t).await?)?;
        check_header(&m2, Some(&m1.from), &self.me)?;
        let Body::Reveal { session: s2, nonce: nonce_a } = m2.body else {
            return Err(Error::Invalid("REVEAL attendu".into()));
        };
        if s2 != session {
            return Err(Error::Auth("session inconnue".into()));
        }
        if commitment(&m1.from, &nonce_a) != *commit_a {
            return Err(Error::Integrity {
                expected: hex::encode(commit_a),
                actual: hex::encode(commitment(&m1.from, &nonce_a)),
            });
        }
        write_frame(send, &self.sign(m1.from, Body::Reveal { session, nonce: nonce_b })).await?;
        Ok((session, nonce_a, nonce_b))
    }

    /// Range la demande reçue, prévient l'UI et renvoie de quoi attendre la décision, avec l'adresse observée du pair.
    fn register_request(
        &self,
        conn: &Connection,
        peer: &str,
        name: &str,
        from: &[u8; 32],
        nonce_b: &[u8; 32],
        nonce_a: &[u8; 32],
    ) -> Result<(oneshot::Receiver<Decision>, EndpointAddr)> {
        let code = verify_code(&self.me, from, nonce_b, nonce_a);
        let req = FriendRequest {
            public_key: peer.to_string(),
            name: name.to_string(),
            verify_code: code,
            received_at: now_secs() as i64,
        };
        self.db.upsert_request(&req, Direction::In)?;
        let (tx, rx) = oneshot::channel();
        lock(&self.state).pending.insert(peer.to_string(), tx);
        // Pair authentifié (signatures, engagement, admission) : on retient l'adresse de sa connexion,
        // utilisée seulement si la demande est acceptée.
        let observed = observed_addr(conn);
        (self.sink)(FriendEvent::IncomingRequest(req));
        Ok((rx, observed))
    }

    /// Attend la décision locale ; `None` si le demandeur ferme le flux ou si le délai expire.
    async fn await_decision(&self, rx: oneshot::Receiver<Decision>, recv: &mut RecvStream) -> Option<Decision> {
        tokio::select! {
            d = rx => d.ok(),
            _ = recv.read_to_end(16) => None,
            () = tokio::time::sleep(self.cfg.decision_ttl) => None,
        }
    }

    /// Après l'écriture de la décision : attend que A ferme la connexion, puis rend le résultat à `accept`/`refuse`.
    async fn close_after_decision(
        &self,
        conn: &Connection,
        peer: &str,
        written: Result<()>,
        reply: oneshot::Sender<Result<()>>,
    ) {
        if written.is_ok() {
            // Attend que A ait lu et fermé la connexion avant de libérer la connexion.
            let _ = tokio::time::timeout(Duration::from_secs(5), conn.closed()).await;
        } else {
            self.drop_undecided(peer);
        }
        let _ = reply.send(written.map_err(|e| Error::Network(e.to_string())));
        conn.close(0u32.into(), b"done");
    }

    /// Décision de croisement pour une demande reçue de `peer`, sans rien changer ([`crate::friend_crossing`]).
    /// Décision de croisement pour une demande reçue de `peer`, sans rien changer ([`crate::friend_crossing`]).
    pub(super) fn crossing_for(&self, peer: &str, from: &[u8; 32]) -> Crossing {
        let st = lock(&self.state);
        crossing(st.outgoing.get(peer).map(|o| o.connected), &self.me, from)
    }

    /// Demande reçue admise et poignée de main faite : notre demande vers ce pair, s'il y en a une, cède. Réévaluée ici
    /// (notre connexion a pu aboutir entre-temps). Faux : la nôtre est gardée, celle-ci doit être refusée.
    pub(super) fn yield_to_incoming(&self, peer: &str, from: &[u8; 32]) -> bool {
        let mut st = lock(&self.state);
        let Some(o) = st.outgoing.get_mut(peer) else {
            return true;
        };
        match crossing(Some(o.connected), &self.me, from) {
            Crossing::KeepMine => false,
            Crossing::None | Crossing::StopDialing | Crossing::YieldMine => {
                o.superseded = true;
                if let Some(tx) = o.cancel.take() {
                    let _ = tx.send(());
                }
                true
            }
        }
    }

    /// Retire une demande qui ne peut plus être décidée (flux fermé, délai écoulé, écriture échouée) et
    /// prévient l'interface si la ligne existait encore.
    pub(super) fn drop_undecided(&self, peer: &str) {
        lock(&self.state).pending.remove(peer);
        if self.db.remove_request(peer).unwrap_or(false) {
            (self.sink)(FriendEvent::RequestRemoved(peer.to_string()));
        }
    }

    pub(super) async fn decide(&self, public_key: &str, accept: bool) -> Result<()> {
        let tx = lock(&self.state)
            .pending
            .remove(public_key)
            .ok_or_else(|| Error::NotFound(format!("demande {public_key}")))?;
        let (reply, rx) = oneshot::channel();
        tx.send(Decision { accept, reply }).map_err(|_| Error::NotFound(format!("demande {public_key} expirée")))?;
        tokio::time::timeout(self.cfg.io_timeout * 2, rx)
            .await
            .map_err(|_| Error::Network("délai dépassé".into()))?
            .map_err(|_| Error::Network("connexion perdue".into()))?
    }
}

/// Nom, engagement et jeton (absent pour une ancienne version) d'une REQUEST.
fn request_parts(m: &Msg) -> Result<(&String, &[u8; 32], Option<&friend_code::Token>)> {
    match &m.body {
        Body::Request { name, commit, token } => Ok((name, commit, Some(token))),
        Body::LegacyRequest { name, commit } => Ok((name, commit, None)),
        _ => Err(Error::Invalid("REQUEST attendu".into())),
    }
}

/// Gestionnaire du protocole, à enregistrer sur un `Router` (déjà fait par `FriendService::start`).
#[derive(Clone)]
pub struct FriendHandler {
    pub(super) shared: Arc<Shared>,
}

impl fmt::Debug for FriendHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FriendHandler")
    }
}

impl ProtocolHandler for FriendHandler {
    async fn accept(&self, conn: Connection) -> std::result::Result<(), AcceptError> {
        let Ok(permit): std::result::Result<OwnedSemaphorePermit, _> =
            self.shared.handshakes.clone().try_acquire_owned()
        else {
            conn.close(0u32.into(), b"");
            return Ok(());
        };
        let io = self.shared.cfg.io_timeout;
        let Ok(Ok((mut send, mut recv))) = tokio::time::timeout(io, conn.accept_bi()).await else {
            return Ok(());
        };
        if let Err(e) = self.shared.respond(&conn, &mut send, &mut recv, permit).await {
            // Rejet silencieux : aucune réponse, simple fermeture.
            tracing::debug!("demande d'ami rejetée : {e}");
            conn.close(0u32.into(), b"");
        }
        Ok(())
    }
}

// ---------- service ----------
