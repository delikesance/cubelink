//! Vie d'un groupe : création, invitations, membres, départ, votes, modpack, versions et fourches.

use std::sync::Arc;

use core_lib::hearth::world;
use core_lib::instance::InstanceKind;
use core_lib::manifest::{build_manifest, pack_pin_hash, ManifestOptions};
use core_lib::types::HearthCard;
use p2p_lib::hearth::model::{GroupId, GroupOp, PackPin};
use p2p_lib::hearth::version::{VersionId, VersionKind};
use p2p_lib::presence::PeerKey;

use super::{gid, key, MAX_NAME};
use crate::error::user_msg;
use crate::hearth::{LeaveError, LEAVE_FLUSH_WAIT};
use crate::state::AppState;

impl AppState {
    /// Empreinte du modpack d'une instance : mods et versions, sans le nom de l'instance.
    pub(crate) async fn pack_pin_of(&self, instance_id: &str) -> Result<PackPin, String> {
        let inst = self.instances.get(instance_id).map_err(|e| user_msg(&e))?;
        let dir = self.instances.game_dir(instance_id).map_err(|e| user_msg(&e))?;
        let i2 = inst.clone();
        let m = tokio::task::spawn_blocking(move || build_manifest(&i2, &dir, &ManifestOptions::default()))
            .await
            .map_err(|_| "calcul de l'empreinte du modpack interrompu".to_string())?
            .map_err(|e| user_msg(&e))?;
        Ok(PackPin { manifest_hash: pack_pin_hash(&m), minecraft: inst.minecraft, loader: inst.loader })
    }

    /// L'instance locale correspond-elle au modpack du groupe ? Les mods sont figés : sinon le jeu ne se connecterait pas.
    pub(crate) async fn hearth_check_pack(&self, g: &GroupId, instance_id: &str) -> Result<(), String> {
        let st = self.hearth.require_state(g)?;
        let pin = self.pack_pin_of(instance_id).await?;
        if pin == st.pack {
            Ok(())
        } else {
            Err("Le modpack de ton instance n'est plus celui du groupe (les mods sont figés). Remets les mêmes mods, ou propose la mise à jour du modpack au groupe depuis la page du serveur.".into())
        }
    }

    /// Crée un groupe depuis une instance : `world` est une sauvegarde de l'instance (copiée chez le groupe), ou `None`
    /// pour un nouveau monde (créé au premier lancement). `members` : clés d'amis acceptés, invités ensuite.
    pub async fn hearth_create(
        self: &Arc<Self>,
        name: &str,
        instance_id: &str,
        world_name: Option<String>,
        members: Vec<String>,
    ) -> Result<HearthCard, String> {
        self.hearth.require_enabled()?;
        let name = name.trim();
        if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
            return Err("le nom du serveur doit faire entre 1 et 64 caractères".into());
        }
        if !crate::commands_instances::valid_id(instance_id) {
            return Err("identifiant d'instance invalide".into());
        }
        self.instances.get(instance_id).map_err(|e| user_msg(&e))?;
        if self.instances.kind(instance_id).map_err(|e| user_msg(&e))? != InstanceKind::Own {
            return Err("seule une de tes instances peut devenir un serveur de groupe".into());
        }
        let mut keys: Vec<PeerKey> = Vec::new();
        for m in &members {
            let k = key(m)?;
            if !self.friends.is_friend(m).map_err(|e| user_msg(&e))? {
                return Err("tu ne peux inviter que des amis acceptés".into());
            }
            if k != self.hearth.me() && !keys.contains(&k) {
                keys.push(k);
            }
        }
        if keys.is_empty() {
            return Err("choisis au moins un ami à inviter".into());
        }
        let game_dir = self.instances.game_dir(instance_id).map_err(|e| user_msg(&e))?;
        let pin = self.pack_pin_of(instance_id).await?;
        let rt = self.hearth.clone();
        // Le magasin de blobs doit être prêt avant de créer quoi que ce soit.
        rt.world()?;
        let g = rt.create_group(name, pin, &keys, instance_id)?;
        let built = async {
            if let Some(save) = world_name {
                let dest = rt.server_dir(&g).join("world");
                let (src_dir, save2, dest2) = (game_dir.clone(), save, dest.clone());
                tokio::task::spawn_blocking(move || {
                    std::fs::create_dir_all(dest2.parent().unwrap_or(&dest2))
                        .map_err(|_| "impossible de créer le dossier du groupe".to_string())?;
                    world::copy_instance_save(&src_dir, &save2, &dest2).map_err(|e| user_msg(&e)).map(|_| ())
                })
                .await
                .map_err(|_| "copie du monde interrompue".to_string())??;
                let v = rt.publish_version(g, &dest, VersionKind::Session, None, 0).await?;
                rt.set_materialized_version(&g, v.id());
            }
            Ok::<(), String>(())
        }
        .await;
        if let Err(e) = built {
            let _ = rt.forget_group(&g);
            return Err(e);
        }
        let rt2 = rt.clone();
        crate::hearth::spawn(async move {
            rt2.send_pending_invites(g).await;
            rt2.probe_group(g).await;
        });
        rt.card(&g).ok_or_else(|| "le groupe n'a pas pu être créé".to_string())
    }

    pub fn hearth_invite_accept(&self, id: &str) -> Result<(), String> {
        self.hearth.require_enabled()?;
        self.hearth.accept_invite(&gid(id)?)
    }

    pub fn hearth_invite_dismiss(&self, id: &str) -> Result<(), String> {
        self.hearth.require_enabled()?;
        self.hearth.dismiss_invite(&gid(id)?);
        Ok(())
    }

    /// Relie le groupe à une instance locale, si son modpack est celui du groupe (après l'avoir installé).
    pub async fn hearth_set_instance(&self, id: &str, instance_id: &str) -> Result<(), String> {
        self.hearth.require_enabled()?;
        let g = gid(id)?;
        if !crate::commands_instances::valid_id(instance_id) {
            return Err("identifiant d'instance invalide".into());
        }
        self.hearth_check_pack(&g, instance_id).await?;
        self.hearth.set_instance(&g, Some(instance_id.to_string()));
        Ok(())
    }

    pub async fn hearth_add_member(&self, id: &str, public_key: &str) -> Result<(), String> {
        self.hearth.require_enabled()?;
        let g = gid(id)?;
        let k = key(public_key)?;
        if !self.friends.is_friend(public_key).map_err(|e| user_msg(&e))? {
            return Err("tu ne peux ajouter que des amis acceptés".into());
        }
        self.hearth.propose(g, GroupOp::AddMember { key: k }).await
    }

    pub async fn hearth_remove_member(&self, id: &str, public_key: &str) -> Result<(), String> {
        self.hearth.require_enabled()?;
        let (g, k) = (gid(id)?, key(public_key)?);
        if k == self.hearth.me() {
            return Err("pour partir, utilise « Quitter le groupe »".into());
        }
        self.hearth.propose(g, GroupOp::RemoveMember { key: k }).await
    }

    /// `force` saute l'attente de la file d'envoi : ma dernière partie, si elle n'est pas encore partie, est perdue pour le groupe.
    pub async fn hearth_leave(self: &Arc<Self>, id: &str, force: bool) -> Result<(), LeaveError> {
        self.hearth.require_enabled()?;
        let g = gid(id)?;
        // Dernier membre : refus AVANT d'arrêter mon serveur, il ne doit rien arriver au monde.
        if self.hearth.state(&g).is_some_and(|s| s.members.len() <= 1) {
            return Err(LeaveError::LastMember);
        }
        if self.hearth.active(&g).is_some() {
            self.hearth_stop(id).await?;
        }
        // #61 : une fin de partie non publiée, mise de côté, est supprimée avec le dossier du groupe.
        if !force && self.hearth.orphan_count(&g) > 0 {
            return Err(LeaveError::OrphanPending);
        }
        // #56 : `forget_group` jette la file d'envoi du groupe. Ma dernière partie (publiée par l'arrêt ci-dessus) doit
        // d'abord être remise à un membre ; sinon rien n'est supprimé et l'écran propose « Quitter quand même ».
        if !force && !self.hearth.flush_group_outbox(&g, LEAVE_FLUSH_WAIT).await {
            return Err(LeaveError::OutboxPending);
        }
        let received = self.hearth.instance_of(&g);
        self.hearth.propose_leave(g).await?;
        // Le groupe a été quitté si la chaîne l'a appliqué ; `forget_group` est aussi appelé par le runtime.
        if self.hearth.state(&g).is_some() {
            self.hearth.forget_group_wait(&g).await?;
        }
        self.drop_unlinked_guest(received.as_deref());
        Ok(())
    }

    /// Supprime le serveur de CE PC seulement : arrête mon serveur s'il tourne, ferme l'accès, libère les blobs et efface le
    /// dossier, sans rien annoncer au groupe. Sert quand « Quitter » ne peut pas aboutir (aucun membre joignable) ou que je veux
    /// seulement faire le ménage ici. Les autres membres me comptent encore dans le groupe : je peux être réinvité.
    pub async fn hearth_forget(self: &Arc<Self>, id: &str) -> Result<(), String> {
        self.hearth.require_enabled()?;
        let g = gid(id)?;
        self.hearth.require_state(&g)?;
        if self.hearth.active(&g).is_some() {
            self.hearth_stop(id).await?;
        }
        let received = self.hearth.instance_of(&g);
        self.hearth.forget_group_wait(&g).await?;
        self.drop_unlinked_guest(received.as_deref());
        Ok(())
    }

    pub async fn hearth_vote(&self, id: &str, proposal_id: &str) -> Result<(), String> {
        self.hearth.require_enabled()?;
        let g = gid(id)?;
        let p: [u8; 32] = hex::decode(proposal_id)
            .ok()
            .and_then(|b| b.try_into().ok())
            .ok_or("identifiant de proposition invalide")?;
        self.hearth.vote(g, p).await
    }

    pub async fn hearth_continue_without(&self, id: &str, public_key: &str) -> Result<(), String> {
        self.hearth.require_enabled()?;
        self.hearth.propose_continue(gid(id)?, key(public_key)?).await
    }

    pub async fn hearth_pack_update(&self, id: &str, instance_id: &str) -> Result<(), String> {
        self.hearth.require_enabled()?;
        let g = gid(id)?;
        if !crate::commands_instances::valid_id(instance_id) {
            return Err("identifiant d'instance invalide".into());
        }
        self.instances.get(instance_id).map_err(|e| user_msg(&e))?;
        let pin = self.pack_pin_of(instance_id).await?;
        if pin == self.hearth.require_state(&g)?.pack {
            return Err("le modpack de cette instance est déjà celui du groupe".into());
        }
        // L'instance liée ne change qu'une fois `PackUpdate` appliqué (voir `HearthRuntime::finalize`).
        self.hearth.propose_pack_update(g, pin, instance_id).await
    }

    pub async fn hearth_restore(&self, id: &str, version_id: &str) -> Result<(), String> {
        self.hearth.require_enabled()?;
        let v = VersionId::from_hex(version_id).ok_or("identifiant de version invalide")?;
        self.hearth.restore(gid(id)?, v).await.map(|_| ())
    }

    pub async fn hearth_resolve_fork(&self, id: &str, version_id: &str) -> Result<(), String> {
        self.hearth.require_enabled()?;
        let v = VersionId::from_hex(version_id).ok_or("identifiant de version invalide")?;
        self.hearth.resolve_fork(gid(id)?, v).await
    }

    /// Publie une fin de partie non publiée (mise de côté après un plantage) : une nouvelle `Session`, enfant de la version
    /// dont elle est partie.
    pub async fn hearth_orphan_publish(&self, id: &str, orphan_id: &str) -> Result<(), String> {
        self.hearth.require_enabled()?;
        self.hearth.orphan_publish(gid(id)?, orphan_id).await.map(|_| ())
    }

    /// Supprime une fin de partie non publiée mise de côté.
    pub async fn hearth_orphan_discard(&self, id: &str, orphan_id: &str) -> Result<(), String> {
        self.hearth.require_enabled()?;
        self.hearth.orphan_discard(gid(id)?, orphan_id).await
    }

    pub fn hearth_set_background(&self, id: &str, on: bool) -> Result<(), String> {
        self.hearth.require_enabled()?;
        let g = gid(id)?;
        self.hearth.require_state(&g)?;
        self.hearth.set_keep_background(&g, on);
        Ok(())
    }
}
