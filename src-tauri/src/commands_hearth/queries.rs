//! Lecture de l'état des groupes : cartes, détail, mondes, invitations, activation et licence.

use core_lib::hearth::world;
use core_lib::types::{HearthCard, HearthDetail, HearthInvite, HearthWorld};

use super::{gid, HearthEula};
use crate::error::user_msg;
use crate::state::AppState;

impl AppState {
    pub fn hearth_list(&self) -> Vec<HearthCard> {
        self.hearth.cards()
    }

    pub async fn hearth_detail(&self, id: &str) -> Result<HearthDetail, String> {
        let g = gid(id)?;
        let rt = self.hearth.clone();
        tokio::task::spawn_blocking(move || rt.detail(&g))
            .await
            .map_err(|_| "lecture du groupe interrompue".to_string())?
    }

    /// Mondes d'une instance, avec leur taille, pour la création d'un groupe.
    pub async fn hearth_worlds(&self, instance_id: &str) -> Result<Vec<HearthWorld>, String> {
        self.hearth.require_enabled()?;
        if !crate::commands_instances::valid_id(instance_id) {
            return Err("identifiant d'instance invalide".into());
        }
        self.instances.get(instance_id).map_err(|e| user_msg(&e))?;
        let dir = self.instances.game_dir(instance_id).map_err(|e| user_msg(&e))?;
        tokio::task::spawn_blocking(move || -> Result<Vec<HearthWorld>, String> {
            let names = world::list_instance_saves(&dir).map_err(|e| user_msg(&e))?;
            Ok(names
                .into_iter()
                .map(|n| HearthWorld { size_bytes: dir_bytes(&dir.join("saves").join(&n)), name: n })
                .collect())
        })
        .await
        .map_err(|_| "lecture des mondes interrompue".to_string())?
    }

    /// Interrupteur de sécurité (docs/hearth.md § 12.1 n° 63) : `false` par défaut.
    pub fn hearth_enabled(&self) -> bool {
        self.hearth.enabled()
    }

    pub fn hearth_set_enabled(&self, on: bool) {
        self.hearth.set_enabled(on);
    }

    pub fn hearth_invites(&self) -> Vec<HearthInvite> {
        self.hearth.invites()
    }

    pub fn hearth_eula(&self) -> HearthEula {
        HearthEula { accepted: self.hearth.eula_accepted(), url: "https://aka.ms/MinecraftEULA".into() }
    }

    pub fn hearth_eula_accept(&self) {
        self.hearth.accept_eula();
    }
}

pub(super) fn dir_bytes(root: &std::path::Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(e.path()),
                Ok(t) if t.is_file() => total += e.metadata().map_or(0, |m| m.len()),
                _ => {}
            }
        }
    }
    total
}
