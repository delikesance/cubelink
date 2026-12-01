//! Téléchargement côté invité : connexions mises en cache, récupération d'un blob.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use core_lib::types::{Error, Result};
use iroh::endpoint::Connection;
use iroh::protocol::Router;
use iroh::EndpointAddr;
use iroh_blobs::{Hash, HashAndFormat};
use n0_future::StreamExt;

use super::{net, InflightGuard, IrohTransport, STATUS_CHANGED};
use crate::transfer::send::{BlobTransport, FetchRequest, Host, CONTROL_ALPN};
use crate::util::lock;

impl IrohTransport {
    fn cached(&self, peer: &str, alpn: &'static [u8]) -> Option<Connection> {
        let conns = lock(&self.conns);
        conns.get(&(peer.to_string(), alpn)).filter(|c| c.close_reason().is_none()).cloned()
    }

    /// Connexion vivante vers `peer` pour `alpn`, réutilisée si possible.
    async fn conn(&self, peer: &str, addr: &EndpointAddr, alpn: &'static [u8]) -> Result<Connection> {
        if let Some(c) = self.cached(peer, alpn) {
            return Ok(c);
        }
        let _g = self.connecting.lock().await;
        if let Some(c) = self.cached(peer, alpn) {
            return Ok(c);
        }
        let c = self.endpoint.connect(addr.clone(), alpn).await.map_err(net)?;
        self.opened.fetch_add(1, Ordering::Relaxed);
        lock(&self.conns).insert((peer.to_string(), alpn), c.clone());
        Ok(c)
    }

    /// Oublie une connexion en échec (la suivante sera rouverte), si c'est bien celle en cache.
    fn forget(&self, peer: &str, alpn: &'static [u8], c: &Connection) {
        let mut conns = lock(&self.conns);
        let key = (peer.to_string(), alpn);
        if conns.get(&key).is_some_and(|x| x.stable_id() == c.stable_id()) {
            conns.remove(&key);
        }
    }

    /// Un fichier sur les connexions partagées : contrôle (sha256 -> BLAKE3) puis blobs.
    async fn fetch_on(
        &self,
        peer: &str,
        addr: &EndpointAddr,
        ctl: &Connection,
        req: &FetchRequest,
        on_bytes: &(dyn Fn(u64) + Send + Sync),
        cancel: &AtomicBool,
    ) -> Result<()> {
        let (mut send, mut recv) = ctl.open_bi().await.map_err(net)?;
        send.write_all(req.sha256.as_bytes()).await.map_err(net)?;
        let mut status = [0u8; 1];
        recv.read_exact(&mut status).await.map_err(net)?;
        if status[0] == STATUS_CHANGED {
            // Pas `Network` : inutile de réessayer automatiquement avec le même manifeste périmé ; l'invité
            // relance « Réessayer » et obtient un manifeste frais.
            return Err(Error::Other(
                "Un fichier a changé chez ton ami pendant le transfert : réessaie dans un instant".into(),
            ));
        }
        if status[0] != 0 {
            return Err(Error::Auth("requête refusée par l'hôte".into()));
        }
        let mut h = [0u8; 32];
        recv.read_exact(&mut h).await.map_err(net)?;
        let hash = Hash::from_bytes(h);

        // 2) transfert iroh-blobs (BLAKE3 vérifié par le protocole) sur la connexion blobs partagée, puis
        // export vers `dest`. Le flux de contrôle `send` reste ouvert jusqu'à la fin : l'hôte tient le créneau
        // de concurrence de ce fichier jusque-là (lâché sur erreur, le flux se termine tout seul).
        let conn = self.conn(peer, addr, iroh_blobs::ALPN).await?;
        // Protégé du ramasse-miettes jusqu'à la fin de l'export ; supprimé du magasin au passage suivant.
        let _keep = InflightGuard::new(&self.protected, hash);
        let r = self.get_blob(&conn, hash, req, on_bytes, cancel).await;
        if matches!(r, Err(Error::Network(_))) || conn.close_reason().is_some() {
            self.forget(peer, iroh_blobs::ALPN, &conn);
        }
        r?;
        let _ = send.finish();
        Ok(())
    }

    async fn get_blob(
        &self,
        conn: &Connection,
        hash: Hash,
        req: &FetchRequest,
        on_bytes: &(dyn Fn(u64) + Send + Sync),
        cancel: &AtomicBool,
    ) -> Result<()> {
        let mut stream = self.store.remote().fetch(conn.clone(), HashAndFormat::raw(hash)).stream();
        // Reprise : iroh-blobs rapatrie le blob entier dans le store (pas de plage exposée ici) ;
        // `dest` est réécrit en entier par l'export. On ne compte en progression que le reste
        // (taille - resume_from) ; le gain réseau n'est pas réalisé côté iroh.
        let skip = req.resume_from;
        let mut last = 0u64;
        let mut reported = 0u64;
        let mut done = false;
        while let Some(item) = stream.next().await {
            if cancel.load(Ordering::Relaxed) {
                // Connexion partagée : on abandonne seulement cette requête (flux lâché), sans fermer.
                return Err(Error::Cancelled);
            }
            match item {
                iroh_blobs::api::remote::GetProgressItem::Progress(n) => {
                    // Un hôte qui envoie plus que la taille du manifeste remplirait le disque : coupé tout de suite
                    // (le flux lâché abandonne la requête), sans attendre la vérification du sha256.
                    if n > req.size {
                        return Err(Error::Invalid(format!(
                            "le pair envoie plus que la taille du manifeste ({n} > {} octets)",
                            req.size
                        )));
                    }
                    if n > last {
                        last = n;
                        let eff = last.saturating_sub(skip);
                        if eff > reported {
                            on_bytes(eff - reported);
                            reported = eff;
                        }
                    }
                }
                iroh_blobs::api::remote::GetProgressItem::Done(_) => {
                    done = true;
                    break;
                }
                iroh_blobs::api::remote::GetProgressItem::Error(e) => return Err(net(e)),
            }
        }
        if !done {
            return Err(Error::Network("transfert interrompu".into()));
        }
        let want = req.size.saturating_sub(skip);
        if reported < want {
            on_bytes(want - reported);
        }
        self.store.blobs().export(hash, &req.dest).await.map_err(net)?;
        Ok(())
    }
}

impl BlobTransport for IrohTransport {
    async fn serve(&self, host: Arc<Host>) -> Result<()> {
        let (control, blobs) = self.handlers(host);
        let router = Router::builder(self.endpoint.clone())
            .accept(CONTROL_ALPN, control)
            .accept(iroh_blobs::ALPN, blobs)
            .spawn();
        *lock(&self.router) = Some(router);
        Ok(())
    }

    async fn fetch(
        &self,
        peer: &str,
        req: &FetchRequest,
        on_bytes: &(dyn Fn(u64) + Send + Sync),
        cancel: &AtomicBool,
    ) -> Result<()> {
        let addr =
            lock(&self.peers).get(peer).cloned().ok_or_else(|| Error::Network(format!("pair inconnu : {peer}")))?;
        if req.resume_from > req.size {
            return Err(Error::Invalid("reprise hors bornes".into()));
        }
        // 1) contrôle : un flux par fichier sur la connexion partagée.
        let ctl = self.conn(peer, &addr, CONTROL_ALPN).await?;
        let r = self.fetch_on(peer, &addr, &ctl, req, on_bytes, cancel).await;
        if matches!(r, Err(Error::Network(_))) || ctl.close_reason().is_some() {
            // La prochaine tentative rouvre une connexion neuve.
            self.forget(peer, CONTROL_ALPN, &ctl);
        }
        r
    }
}
