//! Hôte de transfert : pairs actifs, permis de service et limites par pair.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use core_lib::types::{Error, Result};

use super::{PeerAuthorizer, PeerId, ServeIndex, ServeLimits, ServedFile};
use crate::util::lock;

#[derive(Debug, Default)]
struct PeerState {
    active: usize,
    /// Volume compté pour la session en cours (chaque fichier une seule fois : une reprise ne recompte pas).
    sent: u64,
    /// Fichiers (sha256) déjà comptés dans la session en cours.
    counted: std::collections::HashSet<String>,
}

/// Côté hôte : décide de chaque requête (autorisation, manifeste, limites).
pub struct Host {
    index: ServeIndex,
    authorizer: Arc<dyn PeerAuthorizer>,
    limits: ServeLimits,
    peers: Mutex<HashMap<PeerId, PeerState>>,
    on_drift: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl Host {
    pub fn new(index: ServeIndex, authorizer: Arc<dyn PeerAuthorizer>, limits: ServeLimits) -> Arc<Self> {
        Arc::new(Self { index, authorizer, limits, peers: Mutex::new(HashMap::new()), on_drift: Mutex::new(None) })
    }

    /// Appelé quand un fichier du jeu ne correspond plus à son empreinte annoncée (le manifeste est périmé) :
    /// l'application recalcule alors le manifeste pour que le « Réessayer » de l'invité reparte d'un état frais.
    pub fn set_on_drift(&self, f: Arc<dyn Fn() + Send + Sync>) {
        *lock(&self.on_drift) = Some(f);
    }

    pub(super) fn drift(&self) {
        let f = lock(&self.on_drift).clone();
        if let Some(f) = f {
            f();
        }
    }

    /// Vrai si ce contenu figure dans le manifeste servi (sans réserver de créneau).
    pub(crate) fn serves(&self, sha256: &str) -> bool {
        self.index.get(sha256).is_some()
    }

    /// Contrôle d'accès seul (utilisé aussi à l'ouverture d'une connexion).
    pub fn check_peer(&self, peer: &str) -> Result<()> {
        if self.authorizer.is_allowed(peer) {
            Ok(())
        } else {
            Err(Error::Auth("pair non autorisé".into()))
        }
    }

    /// Autorise (ou refuse) la requête d'un pair pour le contenu `sha256`.
    /// Le `Permit` renvoyé réserve un créneau de concurrence jusqu'à sa libération.
    pub fn authorize(self: &Arc<Self>, peer: &str, sha256: &str) -> Result<Permit> {
        self.check_peer(peer)?;
        let file = self.index.get(sha256).ok_or_else(|| Error::NotFound("contenu absent du manifeste".into()))?.clone();
        if file.size > self.limits.max_file_bytes {
            return Err(Error::Invalid(format!(
                "fichier trop volumineux : {} octets (maximum : {})",
                file.size, self.limits.max_file_bytes
            )));
        }
        self.authorizer.admitted(peer);
        let mut peers = lock(&self.peers);
        let st = peers.entry(peer.to_string()).or_default();
        if st.active >= self.limits.max_concurrent_per_peer {
            return Err(Error::Network("trop de requêtes simultanées pour ce pair".into()));
        }
        let new = !st.counted.contains(sha256);
        if new && st.sent.saturating_add(file.size) > self.limits.max_total_bytes_per_peer {
            return Err(Error::Invalid("volume total maximal atteint pour ce pair".into()));
        }
        st.active += 1;
        if new {
            st.sent += file.size;
            st.counted.insert(sha256.to_string());
        }
        Ok(Permit { host: Arc::clone(self), peer: peer.to_string(), file })
    }

    /// Nouvelle session de transfert pour `peer` (nouvelle connexion de contrôle) : le quota repart de zéro, sauf si
    /// un transfert de ce pair est encore en cours (une connexion parallèle ne remet pas le compteur à zéro).
    pub fn begin_session(&self, peer: &str) {
        let mut peers = lock(&self.peers);
        if let Some(st) = peers.get_mut(peer) {
            if st.active == 0 {
                st.sent = 0;
                st.counted.clear();
            }
        }
    }

    pub fn limits(&self) -> &ServeLimits {
        &self.limits
    }
}

/// Créneau de service accordé. Libéré à la destruction.
pub struct Permit {
    host: Arc<Host>,
    peer: PeerId,
    file: ServedFile,
}

impl Permit {
    pub fn file(&self) -> &ServedFile {
        &self.file
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut peers = lock(&self.host.peers);
        if let Some(st) = peers.get_mut(&self.peer) {
            st.active = st.active.saturating_sub(1);
        }
    }
}
