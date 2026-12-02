//! Tâche N11 : côté hôte du transfert + trait `BlobTransport` (couche réseau remplaçable).
//!
//! Sécurité : seuls les fichiers du manifeste validé sont servables (`ServeIndex`), jamais un chemin
//! fourni par le pair. Les pairs doivent être autorisés (`PeerAuthorizer`). Des limites bornent la
//! taille par fichier, le volume total et les requêtes simultanées par pair.
//!
//! La condition du spike N1 est respectée : `iroh-blobs` n'est utilisé que dans `IrohTransport`,
//! derrière `BlobTransport`. `MemTransport` (tests) n'en dépend pas.

use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use core_lib::types::Result;

mod host;
mod iroh_impl;
mod mem;
mod serve;
#[cfg(test)]
pub(crate) mod tests;

pub use host::{Host, Permit};
pub use iroh_impl::{ControlHandler, GatedBlobsHandler, HostProvider, HostsProvider, IrohTransport};
pub use mem::{MemNetwork, MemTransport};
pub use serve::{AllowList, PeerAuthorizer, ServeIndex, ServeLimits, ServedFile};

/// Identifiant d'un pair : sa clé publique, en texte (z-base32/hex selon le transport).
pub type PeerId = String;

/// Une demande de réception d'un contenu.
#[derive(Debug, Clone)]
pub struct FetchRequest {
    pub sha256: String,
    /// Taille attendue (manifeste) : le transport doit refuser de dépasser.
    pub size: u64,
    /// Fichier temporaire de destination (créé/écrasé par le transport).
    pub dest: PathBuf,
    /// Reprise (N13) : octets déjà présents dans `dest`. Le transport ne reprend que si `dest` a
    /// exactement cette taille (sinon il repart de 0) ; un offset > taille du fichier est `Invalid`.
    /// L'offset n'influe jamais sur l'autorisation côté hôte.
    pub resume_from: u64,
}

/// Couche réseau remplaçable. Le transport n'est PAS de confiance : l'appelant (`recv.rs`) vérifie
/// toujours sha256 et taille.
pub trait BlobTransport: Send + Sync {
    /// Côté hôte : commence à répondre aux requêtes en consultant `host` pour chaque demande.
    fn serve(&self, host: Arc<Host>) -> impl Future<Output = Result<()>> + Send;

    /// Côté invité : récupère un contenu auprès de `peer` vers `req.dest`.
    /// `on_bytes` reçoit les octets écrits au fur et à mesure ; `cancel` interrompt le transfert.
    fn fetch(
        &self,
        peer: &str,
        req: &FetchRequest,
        on_bytes: &(dyn Fn(u64) + Send + Sync),
        cancel: &AtomicBool,
    ) -> impl Future<Output = Result<()>> + Send;
}

/// ALPN du canal de contrôle : l'invité envoie un sha256 (64 octets ASCII), l'hôte répond
/// `[0, blake3 (32 octets)]` si accepté ou `[1]` si refusé.
pub const CONTROL_ALPN: &[u8] = b"cubelink/xfer/0";
