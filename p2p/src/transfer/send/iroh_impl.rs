//! Transport réel au-dessus d'`iroh-blobs` : seul endroit où la bibliothèque est utilisée (condition du spike N1).

mod control;
mod fetch;
#[cfg(test)]
mod tests;
mod transport;

pub use control::{ControlHandler, GatedBlobsHandler, HostProvider, HostsProvider};
pub use transport::IrohTransport;

use control::FileStamp;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use core_lib::types::Error;
use iroh_blobs::Hash;

use crate::util::lock;

/// Statut de contrôle : le fichier du jeu a changé depuis le manifeste (à réessayer avec un manifeste frais).
const STATUS_CHANGED: u8 = 2;

/// Fréquence du ramasse-miettes du magasin de blobs : les blobs reçus (déjà exportés vers le cache) et ceux qui ne
/// sont plus servis (partage arrêté, autre instance) sont supprimés au plus tard à la passe suivante, pour que le
/// magasin ne double pas l'espace occupé par les mods.
const GC_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5 * 60);
/// Délai maximal pour lire la requête d'un invité (64 octets) sur le canal de contrôle.
const CONTROL_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
/// Délai maximal pendant lequel un invité tient un créneau de transfert (fin de son flux de contrôle).
const CONTROL_HOLD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// sha256 -> (BLAKE3, empreinte du fichier au moment de l'import), partagé par les handlers de contrôle.
type KnownMap = Arc<Mutex<HashMap<String, (Hash, FileStamp)>>>;

/// Blobs que le ramasse-miettes doit garder : ceux que l'hôte sert (`known`) et ceux que l'invité est en train de
/// recevoir puis d'exporter (`inflight`, compteur par hash).
#[derive(Default)]
struct Protected {
    known: KnownMap,
    inflight: Mutex<HashMap<Hash, usize>>,
    /// Fournisseur des hôtes servis (posé par `handlers_dynamic`) : sert à ne protéger que ce qui est encore servi.
    host: Mutex<Option<HostsProvider>>,
}

impl Protected {
    /// Les entrées de `known` ne sont protégées que si l'hôte courant sert encore leur sha256 : rien de partagé
    /// (`None`) vide la map, un autre manifeste en retire les fichiers qui n'en font plus partie. Les copies
    /// correspondantes du magasin sont alors ramassées. Un nouveau `Host` du même contenu (recalcul du manifeste)
    /// garde ses entrées : pas de réimport. Le fournisseur est appelé AVANT de prendre le verrou de `known`.
    fn snapshot(&self) -> Vec<Hash> {
        let provider = lock(&self.host).clone();
        let hosts = provider.map(|p| p()).unwrap_or_default();
        let mut v: Vec<Hash> = {
            let mut known = lock(&self.known);
            known.retain(|sha, _| hosts.iter().any(|h| h.serves(sha)));
            known.values().map(|(h, _)| *h).collect()
        };
        v.extend(lock(&self.inflight).keys().copied());
        v
    }
}

/// Protège un blob en cours de réception jusqu'à la fin de son export.
struct InflightGuard<'a> {
    p: &'a Protected,
    hash: Hash,
}

impl<'a> InflightGuard<'a> {
    fn new(p: &'a Protected, hash: Hash) -> Self {
        *lock(&p.inflight).entry(hash).or_default() += 1;
        Self { p, hash }
    }
}

impl Drop for InflightGuard<'_> {
    fn drop(&mut self) {
        let mut m = lock(&self.p.inflight);
        if let Some(n) = m.get_mut(&self.hash) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.hash);
            }
        }
    }
}

fn net(e: impl std::fmt::Debug) -> Error {
    Error::Network(format!("{e:?}"))
}
