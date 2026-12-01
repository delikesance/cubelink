//! Partage d'une instance par l'hôte : manifeste, instantané de config, partage de la partie en cours.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use core_lib::instance::InstanceKind;
use core_lib::manifest::{build_manifest, ManifestOptions};
use core_lib::types::Error;
use p2p_lib::transfer::send::{Host, ServeIndex, ServeLimits};

use super::IrohBackend;
use crate::error::user_msg;
use crate::state::lock;

impl IrohBackend {
    /// Construit le manifeste de l'instance et le sert aux amis acceptés (si `share_mods`).
    pub async fn share_instance(&self, instance_id: &str) -> std::result::Result<(), String> {
        let share_mods = lock(&self.settings).share_mods;
        if !share_mods {
            return Err("le partage de mods avec vos amis est désactivé dans les paramètres".into());
        }
        let inst = self.instances.get(instance_id).map_err(|e| user_msg(&e))?;
        if self.instances.kind(instance_id).map_err(|e| user_msg(&e))? != InstanceKind::Own {
            return Err("seule une de vos instances peut être partagée".into());
        }
        let game_dir = self.instances.game_dir(instance_id).map_err(|e| user_msg(&e))?;
        let (gd, i2) = (game_dir.clone(), inst.clone());
        let opts = ManifestOptions { include_config: true, ..ManifestOptions::default() };
        // Les configs sont COPIÉES puis hachées (le jeu les réécrit en permanence) ; les mods sont servis
        // depuis le jeu et revérifiés à la demande (voir `Host::set_on_drift`).
        let snap = self.snap_root.join(instance_id);
        let snap2 = snap.clone();
        let manifest = tokio::task::spawn_blocking(move || {
            let mut m = build_manifest(&i2, &gd, &opts)?;
            p2p_lib::snapshot::snapshot_config(&mut m, &gd, &snap2)?;
            Ok::<_, Error>(m)
        })
        .await
        .map_err(|_| "calcul du manifeste interrompu".to_string())?
        .map_err(|e| user_msg(&e))?;
        let index = ServeIndex::from_manifest_with(&manifest, |rel| {
            if rel.starts_with(p2p_lib::snapshot::SNAPSHOT_PREFIX) {
                snap.join(rel)
            } else {
                game_dir.join(rel)
            }
        })
        .map_err(|e| user_msg(&e))?;
        let host = Host::new(index, self.authz.clone(), ServeLimits::default());
        let me = self.me.clone();
        host.set_on_drift(Arc::new(move || {
            if let Some(be) = me.upgrade() {
                // `share_instance` n'est pas `Send` : exécuté sur un thread bloquant dédié.
                let h = tokio::runtime::Handle::current();
                tokio::task::spawn_blocking(move || h.block_on(be.reshare_current()));
            }
        }));
        self.manifest_srv.set(Some(&manifest)).map_err(|e| user_msg(&e))?;
        self.share.set(Some(host));
        *lock(&self.current_share) = Some(instance_id.to_string());
        Ok(())
    }

    /// Un fichier de l'hôte a changé depuis le manifeste : le recalcule (une seule fois à la fois) pour que
    /// le prochain essai de l'invité obtienne un manifeste cohérent.
    pub(super) async fn reshare_current(&self) {
        if self.resharing.swap(true, Ordering::SeqCst) {
            return;
        }
        let id = lock(&self.current_share).clone();
        if let Some(id) = id {
            if let Err(e) = self.share_instance(&id).await {
                tracing::warn!("recalcul du manifeste impossible : {e}");
            }
        }
        self.resharing.store(false, Ordering::SeqCst);
    }

    /// Partage l'instance (manifeste + fichiers) et expose le monde LAN `127.0.0.1:world_port` aux amis.
    /// `world_port == 0` : fichiers seulement.
    pub async fn host_start_sharing_impl(&self, instance_id: &str, world_port: u16) -> std::result::Result<(), String> {
        self.share_instance(instance_id).await?;
        // 0 : on ne referme pas un monde déjà détecté (le partage automatique démarre sans port).
        if world_port != 0 {
            self.tunnel.set_world_port(world_port);
        }
        Ok(())
    }

    pub fn host_stop_sharing_impl(&self) {
        self.share.set(None);
        // L'accès (invités, demandes acceptées, membres) ne survit pas à la partie ; les demandes en attente tombent.
        self.authz.access().clear();
        self.join_requests.cancel_all();
        let _ = self.manifest_srv.set(None);
        *lock(&self.current_share) = None;
        self.tunnel.set_world_port(0);
    }

    /// Instance dont le monde et le modpack sont partagés en ce moment (aucune une fois `host_stop_sharing` passé).
    pub fn shared_instance(&self) -> Option<String> {
        lock(&self.current_share).clone()
    }
}
