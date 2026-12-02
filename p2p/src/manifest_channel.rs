//! Canal de manifeste (ALPN `cubelink/manifest/1`) : l'invité demande à l'hôte le manifeste validé
//! de l'instance partagée.
//!
//! Protocole : l'invité ouvre un flux bidirectionnel et écrit 1 octet (`b'M'`) ; l'hôte répond
//! le manifeste en JSON puis termine son flux. Tout refus (pair non autorisé, rien de partagé,
//! requête inconnue) = fermeture de connexion avec un code, sans donnée.
//!
//! Modpack d'un serveur de groupe : `b'G'` suivi des 16 octets de l'identifiant du groupe. Le membre qui le
//! reçoit répond le manifeste du modpack du groupe (calculé à la demande par [`GroupPackSource`], qui décide
//! seule de qui y a droit), même s'il ne partage aucune partie.
//!
//! Sécurité : l'hôte ne sert QUE un manifeste qui a passé `validate_manifest` (à `set`) et
//! seulement aux pairs autorisés ; la taille est bornée des deux côtés (`MAX_MANIFEST_BYTES`) ;
//! l'invité revalide le manifeste reçu (l'hôte n'est pas de confiance).

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use core_lib::manifest::validate_manifest;
use core_lib::types::{Error, Manifest, Result};
use iroh::endpoint::Connection;
use iroh::protocol::{AcceptError, ProtocolHandler};
use iroh::{Endpoint, EndpointAddr};
use tokio::time::timeout;

use crate::reach::{Reach, CLOSE_BAD_REQUEST, CLOSE_DENIED, CLOSE_NOT_SHARED};
use crate::transfer::send::PeerAuthorizer;

/// ALPN du canal de manifeste.
pub const MANIFEST_ALPN: &[u8] = b"cubelink/manifest/1";
/// Taille maximale d'un manifeste sérialisé (octets).
pub const MAX_MANIFEST_BYTES: usize = 4 * 1024 * 1024;
const REQUEST: u8 = b'M';
const REQUEST_GROUP: u8 = b'G';
/// Délai d'une requête de modpack de groupe : le membre hache les fichiers de son instance à la demande.
const GROUP_TIMEOUT: Duration = Duration::from_secs(120);

/// Réponse d'une [`GroupPackSource`] : le manifeste, ou la raison du refus.
pub type GroupPackFuture = Pin<Box<dyn Future<Output = std::result::Result<Manifest, Reach>> + Send + 'static>>;

/// Côté membre : manifeste du modpack d'un groupe pour le pair `peer` (clé hexadécimale). Refuse (`Err`) un
/// pair qui n'est pas membre du groupe, ou quand ce PC n'a pas le modpack du groupe.
pub trait GroupPackSource: Send + Sync {
    fn group_manifest(&self, peer: &str, group: [u8; 16]) -> GroupPackFuture;
}
/// Délai d'une requête (connexion + réponse), et durée pendant laquelle l'hôte attend l'invité.
const NET_TIMEOUT: Duration = Duration::from_secs(15);
/// Délai pour établir la connexion : au-delà, l'ami est considéré hors ligne (échec rapide).
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);

struct Inner {
    authorizer: Arc<dyn PeerAuthorizer>,
    /// Manifeste sérialisé de l'instance partagée (`None` : rien n'est partagé).
    current: Mutex<Option<Arc<Vec<u8>>>>,
    /// Modpacks des serveurs de groupe (`None` : aucun servi).
    groups: Mutex<Option<Arc<dyn GroupPackSource>>>,
}

/// Côté hôte : détient le manifeste partagé et fournit le `ProtocolHandler` du `Router`.
#[derive(Clone)]
pub struct ManifestServer {
    inner: Arc<Inner>,
}

impl ManifestServer {
    pub fn new(authorizer: Arc<dyn PeerAuthorizer>) -> Self {
        Self { inner: Arc::new(Inner { authorizer, current: Mutex::new(None), groups: Mutex::new(None) }) }
    }

    /// Source des modpacks de groupe (requête `b'G'`).
    pub fn set_group_source(&self, source: Arc<dyn GroupPackSource>) {
        *crate::util::lock(&self.inner.groups) = Some(source);
    }

    /// Définit le manifeste partagé (`None` : arrête le partage). Refuse un manifeste invalide ou
    /// trop volumineux : l'ancien reste alors en place.
    pub fn set(&self, manifest: Option<&Manifest>) -> Result<()> {
        let bytes = match manifest {
            None => None,
            Some(m) => Some(Arc::new(encode(m)?)),
        };
        *crate::util::lock(&self.inner.current) = bytes;
        Ok(())
    }

    /// À enregistrer dans le `Router` sous [`MANIFEST_ALPN`].
    pub fn handler(&self) -> ManifestHandler {
        ManifestHandler { inner: self.inner.clone() }
    }
}

/// `ProtocolHandler` du canal de manifeste.
#[derive(Clone)]
pub struct ManifestHandler {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for ManifestHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ManifestHandler")
    }
}

/// Manifeste validé et sérialisé, borné en taille.
fn encode(m: &Manifest) -> Result<Vec<u8>> {
    validate_manifest(m)?;
    let b = serde_json::to_vec(m).map_err(|e| Error::Other(format!("manifeste : {e}")))?;
    if b.len() > MAX_MANIFEST_BYTES {
        return Err(Error::Invalid(format!("manifeste trop volumineux : {} octets", b.len())));
    }
    Ok(b)
}

impl ManifestHandler {
    /// Manifeste de la partie partagée, ou le code de fermeture du refus.
    fn solo(&self, peer: &str) -> std::result::Result<Arc<Vec<u8>>, u32> {
        let current = crate::util::lock(&self.inner.current).clone();
        if !self.inner.authorizer.is_allowed(peer) {
            return Err(self.inner.authorizer.denial(peer).close_code().unwrap_or(CLOSE_DENIED));
        }
        let bytes = current.ok_or(CLOSE_NOT_SHARED)?;
        self.inner.authorizer.admitted(peer);
        Ok(bytes)
    }

    /// Manifeste du modpack du groupe `group`, ou le code de fermeture du refus.
    async fn group(&self, peer: &str, group: [u8; 16]) -> std::result::Result<Arc<Vec<u8>>, u32> {
        let source = crate::util::lock(&self.inner.groups).clone().ok_or(CLOSE_NOT_SHARED)?;
        let m = source.group_manifest(peer, group).await.map_err(|r| r.close_code().unwrap_or(CLOSE_DENIED))?;
        encode(&m).map(Arc::new).map_err(|_| CLOSE_NOT_SHARED)
    }
}

impl ProtocolHandler for ManifestHandler {
    async fn accept(&self, conn: Connection) -> std::result::Result<(), AcceptError> {
        let peer = conn.remote_id().to_string();
        // `None` : requête illisible ; `Some(Err(code))` : refus annoncé par son code.
        let outcome = async {
            let (mut send, mut recv) = timeout(NET_TIMEOUT, conn.accept_bi()).await.ok()?.ok()?;
            let mut kind = [0u8; 1];
            timeout(NET_TIMEOUT, recv.read_exact(&mut kind)).await.ok()?.ok()?;
            let answer = match kind[0] {
                REQUEST => self.solo(&peer),
                REQUEST_GROUP => {
                    let mut group = [0u8; 16];
                    timeout(NET_TIMEOUT, recv.read_exact(&mut group)).await.ok()?.ok()?;
                    self.group(&peer, group).await
                }
                _ => return None,
            };
            let bytes = match answer {
                Ok(b) => b,
                Err(code) => return Some(Err(code)),
            };
            send.write_all(&bytes).await.ok()?;
            send.finish().ok()?;
            // Laisse l'invité lire avant de fermer la connexion.
            let _ = timeout(NET_TIMEOUT, conn.closed()).await;
            Some(Ok(()))
        }
        .await;
        match outcome {
            Some(Ok(())) => {}
            Some(Err(code)) => conn.close(code.into(), b"denied"),
            None => conn.close(CLOSE_BAD_REQUEST.into(), b"bad request"),
        }
        Ok(())
    }
}

/// Côté invité : récupère le manifeste de l'hôte `peer` (adresse déjà connue, ex. via le code ami).
/// Le manifeste reçu est borné en taille et revalidé.
///
/// Échecs distincts (`Error::Other` avec le message de [`Reach`]) : ami hors ligne (connexion impossible
/// en [`CONNECT_TIMEOUT`]), refus (pas ami / partage de mods désactivé) et rien d'ouvert.
pub async fn fetch_manifest(endpoint: &Endpoint, peer: impl Into<EndpointAddr>) -> Result<Manifest> {
    request(endpoint, peer.into(), &[REQUEST], NET_TIMEOUT).await
}

/// Côté membre : récupère le manifeste du modpack du groupe `group` chez le membre `peer`. Mêmes échecs que
/// [`fetch_manifest`] ; le membre qui n'a pas le modpack répond comme « rien d'ouvert ».
pub async fn fetch_group_manifest(
    endpoint: &Endpoint,
    peer: impl Into<EndpointAddr>,
    group: [u8; 16],
) -> Result<Manifest> {
    let mut req = vec![REQUEST_GROUP];
    req.extend_from_slice(&group);
    request(endpoint, peer.into(), &req, GROUP_TIMEOUT).await
}

async fn request(endpoint: &Endpoint, peer: EndpointAddr, req: &[u8], limit: Duration) -> Result<Manifest> {
    let net = |e: String| Error::Network(format!("manifeste : {e}"));
    let refused = |r: Reach| Error::Other(r.message().to_string());
    let work = async {
        let conn = match timeout(CONNECT_TIMEOUT, endpoint.connect(peer, MANIFEST_ALPN)).await {
            Ok(Ok(c)) => c,
            _ => return Err(refused(Reach::Offline)),
        };
        // L'hôte qui refuse ferme la connexion : l'échec peut survenir à n'importe quelle étape
        // (ouverture du flux, écriture, lecture) ; on cherche alors la raison de fermeture.
        let exchange = async {
            let (mut send, mut recv) = conn.open_bi().await.map_err(|e| e.to_string())?;
            send.write_all(req).await.map_err(|e| e.to_string())?;
            send.finish().map_err(|e| e.to_string())?;
            recv.read_to_end(MAX_MANIFEST_BYTES).await.map_err(|e| e.to_string())
        }
        .await;
        let res = match exchange {
            Ok(b) => Ok(b),
            Err(e) => match Reach::from_conn_settled(&conn).await {
                Some(r) => Err(refused(r)),
                None => Err(net(e)),
            },
        };
        conn.close(0u32.into(), b"done");
        let bytes = res?;
        let m: Manifest =
            serde_json::from_slice(&bytes).map_err(|e| Error::Invalid(format!("manifeste illisible : {e}")))?;
        validate_manifest(&m)?;
        Ok(m)
    };
    timeout(limit, work).await.map_err(|_| Error::Network("manifeste : délai dépassé".into()))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer::send::AllowList;
    use core_lib::types::{Loader, LoaderSpec, ManifestFile};
    use iroh::endpoint::presets;
    use iroh::protocol::Router;

    fn manifest() -> Manifest {
        Manifest {
            name: "M".into(),
            minecraft: "1.21.1".into(),
            loader: LoaderSpec { loader: Loader::Fabric, version: "0.16.0".into() },
            java_major: 21,
            files: vec![ManifestFile {
                path: "mods/a.jar".into(),
                size: 3,
                sha256: "a".repeat(64),
                sha1: None,
                cf_fingerprint: None,
            }],
        }
    }

    async fn ep(alpn: bool) -> Endpoint {
        let b = Endpoint::builder(presets::Minimal).relay_mode(iroh::RelayMode::Disabled);
        let b = if alpn { b.alpns(vec![MANIFEST_ALPN.to_vec()]) } else { b };
        b.bind().await.unwrap()
    }

    #[test]
    fn set_rejects_invalid_manifest_and_keeps_previous() {
        let srv = ManifestServer::new(Arc::new(AllowList::default()));
        srv.set(Some(&manifest())).unwrap();
        let mut bad = manifest();
        bad.files[0].path = "../evil".into();
        assert!(srv.set(Some(&bad)).is_err());
        assert!(srv.inner.current.lock().unwrap().is_some(), "l'ancien manifeste reste");
        srv.set(None).unwrap();
        assert!(srv.inner.current.lock().unwrap().is_none());
    }

    #[tokio::test]
    #[ignore = "ouvre de vrais sockets UDP locaux ; lancer avec --ignored"]
    async fn manifest_served_to_allowed_peer_only() {
        let (host, guest, stranger) = (ep(true).await, ep(false).await, ep(false).await);
        let srv = ManifestServer::new(Arc::new(AllowList(vec![guest.id().to_string()])));
        let _router = Router::builder(host.clone()).accept(MANIFEST_ALPN, srv.handler()).spawn();

        // Rien de partagé : refusé même pour un pair autorisé, avec une raison distincte.
        assert!(
            matches!(fetch_manifest(&guest, host.addr()).await, Err(Error::Other(m)) if m == Reach::NothingShared.message())
        );
        srv.set(Some(&manifest())).unwrap();
        assert_eq!(fetch_manifest(&guest, host.addr()).await.unwrap(), manifest());
        assert!(
            matches!(fetch_manifest(&stranger, host.addr()).await, Err(Error::Other(m)) if m == Reach::NotFriend.message())
        );
        // Fin du partage.
        srv.set(None).unwrap();
        assert!(fetch_manifest(&guest, host.addr()).await.is_err());
    }

    struct OnlyGroup {
        member: String,
        group: [u8; 16],
    }

    impl GroupPackSource for OnlyGroup {
        fn group_manifest(&self, peer: &str, group: [u8; 16]) -> GroupPackFuture {
            let ok = peer == self.member && group == self.group;
            Box::pin(async move {
                if ok {
                    Ok(manifest())
                } else {
                    Err(Reach::NotInvited)
                }
            })
        }
    }

    #[tokio::test]
    #[ignore = "ouvre de vrais sockets UDP locaux ; lancer avec --ignored"]
    async fn group_pack_served_to_members_without_any_share() {
        let (host, member, other) = (ep(true).await, ep(false).await, ep(false).await);
        // Personne n'est autorisé pour la partie solo, et rien n'est partagé : seul le modpack du groupe est servi.
        let srv = ManifestServer::new(Arc::new(AllowList::default()));
        let _router = Router::builder(host.clone()).accept(MANIFEST_ALPN, srv.handler()).spawn();
        let g = [7u8; 16];
        // Sans source : comme « rien d'ouvert ».
        assert!(
            matches!(fetch_group_manifest(&member, host.addr(), g).await, Err(Error::Other(m)) if m == Reach::NothingShared.message())
        );
        srv.set_group_source(Arc::new(OnlyGroup { member: member.id().to_string(), group: g }));
        assert_eq!(fetch_group_manifest(&member, host.addr(), g).await.unwrap(), manifest());
        assert!(
            matches!(fetch_group_manifest(&member, host.addr(), [8u8; 16]).await, Err(Error::Other(m)) if m == Reach::NotInvited.message())
        );
        assert!(
            matches!(fetch_group_manifest(&other, host.addr(), g).await, Err(Error::Other(m)) if m == Reach::NotInvited.message())
        );
        // La partie solo reste fermée au membre.
        assert!(fetch_manifest(&member, host.addr()).await.is_err());
    }
}
