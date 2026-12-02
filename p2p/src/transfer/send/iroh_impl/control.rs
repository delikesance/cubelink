//! Côté hôte : canal de contrôle (empreinte BLAKE3 d'un fichier servi) et service des blobs filtré.

use std::path::Path;
use std::sync::Arc;

use core_lib::types::Error;
use iroh::endpoint::Connection;
use iroh::protocol::{AcceptError, ProtocolHandler};
use iroh_blobs::api::blobs::{AddPathOptions, ImportMode};
use iroh_blobs::store::fs::FsStore;
use iroh_blobs::{BlobFormat, BlobsProtocol, Hash};

use super::{net, KnownMap, CONTROL_HOLD_TIMEOUT, CONTROL_READ_TIMEOUT, STATUS_CHANGED};
use crate::transfer::send::{Host, Permit};
use crate::util::lock;

/// Fournit l'hôte courant (`None` : rien n'est partagé, tout est refusé). Permet à une application
/// de changer d'instance partagée sans recréer le `Router`.
pub type HostProvider = Arc<dyn Fn() -> Option<Arc<Host>> + Send + Sync>;

/// Fournit les hôtes servis en ce moment (vide : rien n'est partagé, tout est refusé).
pub type HostsProvider = Arc<dyn Fn() -> Vec<Arc<Host>> + Send + Sync>;

/// Canal de contrôle (ALPN [`CONTROL_ALPN`](crate::transfer::send::CONTROL_ALPN)) : traduit sha256 -> BLAKE3 pour les seuls fichiers
/// du manifeste. À enregistrer dans un `Router` (voir [`IrohTransport::handlers`](super::IrohTransport::handlers)).
#[derive(Clone)]
pub struct ControlHandler {
    pub(super) hosts: HostsProvider,
    pub(super) store: FsStore,
    /// sha256 -> (BLAKE3, empreinte du fichier au moment de l'import), rempli paresseusement.
    /// L'entrée n'est valable que si le fichier vivant n'a pas changé (taille + date de modification) :
    /// sinon un fichier altéré puis réparé resterait servi sous son ancien BLAKE3. Purgée par le ramasse-miettes
    /// (voir `Protected::snapshot`) dès que l'hôte courant ne sert plus le fichier.
    pub(super) known: KnownMap,
}

impl std::fmt::Debug for ControlHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ControlHandler")
    }
}

/// Taille et date de modification d'un fichier : détecte qu'il a changé depuis l'import.
pub(super) type FileStamp = (u64, Option<std::time::SystemTime>);

fn stamp(path: &Path) -> Option<FileStamp> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.len(), m.modified().ok()))
}

/// Échec d'une requête de contrôle : refus (autorisation…) ou fichier modifié depuis le manifeste.
#[derive(Debug)]
pub(super) enum AnswerErr {
    Refused,
    Changed,
}

impl From<Error> for AnswerErr {
    fn from(e: Error) -> Self {
        match e {
            // Contenu absent du manifeste de l'hôte : l'hôte l'a recalculé depuis (ou le manifeste de l'invité est périmé).
            Error::NotFound(_) => AnswerErr::Changed,
            _ => AnswerErr::Refused,
        }
    }
}

impl ControlHandler {
    pub(super) async fn answer(&self, peer: &str, sha: &str) -> std::result::Result<(Permit, Hash), AnswerErr> {
        let hosts: Vec<Arc<Host>> = (self.hosts)().into_iter().filter(|h| h.check_peer(peer).is_ok()).collect();
        // L'hôte qui sert ce fichier ; à défaut, un hôte du pair, qui répondra « contenu absent du manifeste ».
        let host = hosts
            .iter()
            .find(|h| h.serves(sha))
            .or_else(|| hosts.first())
            .cloned()
            .ok_or_else(|| Error::Auth("rien n'est partagé".into()))?;
        let permit = host.authorize(peer, sha)?;
        // Empreinte prise AVANT l'import : si le fichier change pendant, l'entrée sera périmée au prochain appel.
        let now = stamp(&permit.file().path);
        let cached = lock(&self.known).get(sha).copied();
        let hash = match cached {
            Some((h, st)) if now.is_some() && Some(st) == now => h,
            _ => {
                // Jamais d'import d'un fichier qui ne correspond pas à l'empreinte annoncée (le jeu l'a réécrit
                // depuis le manifeste) : on refuse proprement et l'hôte recalcule son manifeste.
                let path = permit.file().path.clone();
                let live = tokio::task::spawn_blocking(move || crate::snapshot::sha256_of(&path)).await;
                if !matches!(&live, Ok(Ok(h)) if h == sha) {
                    host.drift();
                    return Err(AnswerErr::Changed);
                }
                // Étiquette TEMPORAIRE : un `.await` direct poserait une étiquette persistante (nom « auto-… ») qui
                // protège la copie du ramasse-miettes pour toujours, même une fois `known` purgé (#90).
                let tag = self
                    .store
                    .blobs()
                    .add_path_with_opts(AddPathOptions {
                        path: permit.file().path.clone(),
                        format: BlobFormat::Raw,
                        mode: ImportMode::Copy,
                    })
                    .temp_tag()
                    .await
                    .map_err(net)?;
                let hash = tag.hash();
                // Toujours inscrit (le blob reste protégé du ramasse-miettes tant que l'hôte le sert). Sans
                // empreinte lisible, l'entrée ne sera jamais réutilisée (`now` absent) : nouvel import au prochain appel.
                // L'étiquette temporaire n'est lâchée qu'après l'inscription : pas de fenêtre sans protection.
                lock(&self.known).insert(sha.to_string(), (hash, now.unwrap_or((u64::MAX, None))));
                drop(tag);
                hash
            }
        };
        Ok((permit, hash))
    }
}

impl ProtocolHandler for ControlHandler {
    async fn accept(&self, conn: Connection) -> std::result::Result<(), AcceptError> {
        let peer = conn.remote_id().to_string();
        // Comme les blobs : un pair qui n'est pas ami (ou rien de partagé) est refusé dès la connexion.
        let allowed: Vec<Arc<Host>> = (self.hosts)().into_iter().filter(|h| h.check_peer(&peer).is_ok()).collect();
        if allowed.is_empty() {
            conn.close(1u32.into(), b"unauthorized");
            return Ok(());
        }
        for h in &allowed {
            h.begin_session(&peer);
        }
        // Chaque requête = un flux bidi ; le créneau est tenu jusqu'à la fermeture côté invité.
        while let Ok((mut send, mut recv)) = conn.accept_bi().await {
            let this = self.clone();
            let peer = peer.clone();
            tokio::spawn(async move {
                let mut sha = [0u8; 64];
                if !matches!(tokio::time::timeout(CONTROL_READ_TIMEOUT, recv.read_exact(&mut sha)).await, Ok(Ok(()))) {
                    return;
                }
                let sha = String::from_utf8_lossy(&sha).into_owned();
                match this.answer(&peer, &sha).await {
                    Ok((_permit, hash)) => {
                        let mut msg = vec![0u8];
                        msg.extend_from_slice(hash.as_bytes());
                        if send.write_all(&msg).await.is_err() {
                            return;
                        }
                        let _ = send.finish();
                        // Attend que l'invité ait terminé (fin de son flux) avant de libérer le créneau.
                        let _ = tokio::time::timeout(CONTROL_HOLD_TIMEOUT, recv.read_to_end(16)).await;
                    }
                    Err(e) => {
                        let code = if matches!(e, AnswerErr::Changed) { STATUS_CHANGED } else { 1u8 };
                        let _ = send.write_all(&[code]).await;
                        let _ = send.finish();
                    }
                }
            });
        }
        Ok(())
    }
}

/// Protège le protocole iroh-blobs (ALPN `iroh_blobs::ALPN`) : connexions refusées si le pair
/// n'est pas autorisé ou si rien n'est partagé.
pub struct GatedBlobsHandler {
    pub(super) hosts: HostsProvider,
    pub(super) inner: BlobsProtocol,
}

impl std::fmt::Debug for GatedBlobsHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GatedBlobsHandler")
    }
}

impl ProtocolHandler for GatedBlobsHandler {
    async fn accept(&self, conn: Connection) -> std::result::Result<(), AcceptError> {
        let peer = conn.remote_id().to_string();
        let ok = (self.hosts)().iter().any(|h| h.check_peer(&peer).is_ok());
        if !ok {
            conn.close(1u32.into(), b"unauthorized");
            return Ok(());
        }
        self.inner.accept(conn).await
    }
}
