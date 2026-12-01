//! Découverte d'adresses par un dossier partagé, **réservée aux tests** (mode test, E2E, tests d'intégration).
//!
//! Le code ami ne porte jamais d'adresse (`mcl2-`) : en production, la DHT Mainline les donne. Les tests ne vont pas
//! sur Internet ; deux applications de la même machine s'y retrouvent ainsi : chacune écrit ses adresses **loopback**
//! dans `<dossier>/<clé hex>`, l'autre les y lit à partir de la seule clé du code.
//!
//! Le dossier peut être partagé avec d'autres utilisateurs : jamais de lien symbolique suivi (dossier ni fichier),
//! fichier temporaire au nom aléatoire créé en exclusif, lecture bornée, et seules des adresses loopback sont écrites
//! et crues.

use std::io::{Read, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use iroh::address_lookup::{AddressLookup, EndpointData, EndpointInfo, Error, Item};
use iroh::{EndpointId, TransportAddr};
use n0_future::boxed::BoxStream;
use n0_future::stream::{self, StreamExt};

/// Provenance affichée dans les traces d'iroh.
const PROVENANCE: &str = "cubelink_dir_lookup";
/// Taille lue au plus dans un fichier d'adresses.
const MAX_FILE_BYTES: u64 = 4096;
/// Adresses crues au plus par pair.
const MAX_ADDRS: usize = 16;

#[derive(Debug, Clone)]
pub struct DirLookup {
    dir: PathBuf,
    me: EndpointId,
}

impl DirLookup {
    /// `me` : clé de l'endpoint qui publie (ses adresses vont dans `<dir>/<me>`).
    pub fn new(dir: impl Into<PathBuf>, me: EndpointId) -> Self {
        Self { dir: dir.into(), me }
    }

    fn path_of(&self, id: &EndpointId) -> PathBuf {
        self.dir.join(hex::encode(id.as_bytes()))
    }
}

/// Pur : une adresse loopback par ligne, au plus [`MAX_ADDRS`] ; le reste est ignoré.
fn parse_addrs(text: &str) -> Vec<SocketAddr> {
    text.lines()
        .filter_map(|l| l.trim().parse::<SocketAddr>().ok())
        .filter(|a| a.ip().is_loopback())
        .take(MAX_ADDRS)
        .collect()
}

/// Pur : l'adresse loopback de chaque port ouvert (`127.0.0.1` pour IPv4, `[::1]` pour IPv6), sans doublon. L'endpoint
/// écoute sur toutes les interfaces : ces adresses suffisent sur la même machine et ne révèlent aucune IP du réseau.
fn loopback_of<'a>(addrs: impl Iterator<Item = &'a SocketAddr>) -> Vec<SocketAddr> {
    use std::net::{Ipv4Addr, Ipv6Addr};
    let mut out: Vec<SocketAddr> = Vec::new();
    for a in addrs {
        let lo = if a.is_ipv4() {
            SocketAddr::from((Ipv4Addr::LOCALHOST, a.port()))
        } else {
            SocketAddr::from((Ipv6Addr::LOCALHOST, a.port()))
        };
        if !out.contains(&lo) {
            out.push(lo);
        }
    }
    out
}

/// Vrai si `path` est un vrai dossier (pas un lien symbolique).
fn is_real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_dir())
}

/// Crée le dossier (privé sous Unix) s'il manque ; refuse un lien symbolique.
fn ensure_dir(dir: &Path) -> std::io::Result<()> {
    if !dir.exists() {
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(dir)?;
    }
    if is_real_dir(dir) {
        Ok(())
    } else {
        Err(std::io::Error::other("le dossier de découverte n'est pas un vrai dossier"))
    }
}

/// Écrit d'un bloc : fichier temporaire au nom aléatoire créé en exclusif (jamais un fichier existant ni un lien),
/// puis renommage. Un lecteur ne voit jamais un fichier à moitié écrit.
fn write_atomic(dir: &Path, path: &Path, text: &str) -> std::io::Result<()> {
    use rand::Rng;
    let mut suffix = [0u8; 8];
    rand::rand_core::UnwrapErr(rand::rngs::SysRng).fill_bytes(&mut suffix);
    let tmp = dir.join(format!(".{}.tmp", hex::encode(suffix)));
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    f.write_all(text.as_bytes())?;
    drop(f);
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Lit un fichier d'adresses : refusé si ce n'est pas un fichier ordinaire (lien, tube…), lecture bornée.
fn read_bounded(path: &Path) -> Option<String> {
    if !std::fs::symlink_metadata(path).ok()?.file_type().is_file() {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(path).ok()?.take(MAX_FILE_BYTES).read_to_string(&mut text).ok()?;
    Some(text)
}

impl AddressLookup for DirLookup {
    fn publish(&self, data: &EndpointData) {
        let text: String = loopback_of(data.ip_addrs()).iter().map(|a| format!("{a}\n")).collect();
        if let Err(e) = ensure_dir(&self.dir).and_then(|()| write_atomic(&self.dir, &self.path_of(&self.me), &text)) {
            tracing::warn!("annuaire de test : écriture impossible : {e}");
        }
    }

    fn resolve(&self, id: EndpointId) -> Option<BoxStream<Result<Item, Error>>> {
        if !is_real_dir(&self.dir) {
            return None;
        }
        let addrs = parse_addrs(&read_bounded(&self.path_of(&id))?);
        if addrs.is_empty() {
            return None;
        }
        let data = EndpointData::new(addrs.into_iter().map(TransportAddr::Ip).collect());
        let item = Item::new(EndpointInfo::from_parts(id, data), PROVENANCE, None);
        Some(stream::iter(Some(Ok(item))).boxed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lit_les_adresses_loopback_seulement_et_bornees() {
        assert_eq!(
            parse_addrs("127.0.0.1:4000\nnimporte\n[::1]:5\n192.0.2.1:9\n"),
            vec!["127.0.0.1:4000".parse().unwrap(), "[::1]:5".parse().unwrap()]
        );
        let many: String = (1..100).map(|p| format!("127.0.0.1:{p}\n")).collect();
        assert_eq!(parse_addrs(&many).len(), MAX_ADDRS);
    }

    #[test]
    fn publie_le_loopback_de_chaque_port_ouvert() {
        let ips: Vec<SocketAddr> =
            ["192.168.1.5:4000", "10.0.0.2:4000", "[2a01::1]:4001"].iter().map(|s| s.parse().unwrap()).collect();
        assert_eq!(
            loopback_of(ips.iter()),
            vec!["127.0.0.1:4000".parse::<SocketAddr>().unwrap(), "[::1]:4001".parse().unwrap()]
        );
    }

    #[cfg(unix)]
    #[test]
    fn ne_suit_aucun_lien_symbolique() {
        let root = tempfile::tempdir().unwrap();
        let victime = root.path().join("victime");
        std::fs::write(&victime, "intact").unwrap();
        // Dossier de découverte remplacé par un lien : rien n'est écrit ni lu à travers.
        let lien = root.path().join("annuaire");
        std::os::unix::fs::symlink(root.path(), &lien).unwrap();
        assert!(ensure_dir(&lien).is_err());
        // Fichier d'adresses remplacé par un lien : ignoré à la lecture.
        let dir = root.path().join("vrai");
        ensure_dir(&dir).unwrap();
        std::os::unix::fs::symlink(&victime, dir.join("cle")).unwrap();
        assert!(read_bounded(&dir.join("cle")).is_none());
        assert_eq!(std::fs::read_to_string(&victime).unwrap(), "intact");
    }

    /// Deux endpoints du même dossier se joignent avec la seule clé (aucune adresse fournie).
    #[tokio::test]
    async fn deux_endpoints_se_trouvent_par_le_dossier() {
        const ALPN: &[u8] = b"cubelink/test-dir";
        let dir = tempfile::tempdir().unwrap();
        let a = crate::relay::build_endpoint_with(
            iroh::SecretKey::generate(),
            vec![ALPN.to_vec()],
            None,
            crate::relay::Lookup::Dir(dir.path().into()),
        )
        .await
        .unwrap();
        let b = crate::relay::build_endpoint_with(
            iroh::SecretKey::generate(),
            vec![],
            None,
            crate::relay::Lookup::Dir(dir.path().into()),
        )
        .await
        .unwrap();
        let accept = tokio::spawn({
            let a = a.clone();
            async move { a.accept().await.unwrap().await.unwrap() }
        });
        let mut found = false;
        for _ in 0..50 {
            if dir.path().join(hex::encode(a.id().as_bytes())).exists() {
                found = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        assert!(found, "A publie ses adresses dans le dossier");
        let conn =
            tokio::time::timeout(std::time::Duration::from_secs(10), b.connect(iroh::EndpointAddr::new(a.id()), ALPN))
                .await
                .unwrap()
                .unwrap();
        assert_eq!(conn.remote_id(), a.id());
        accept.abort();
    }
}
