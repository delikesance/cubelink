//! « Installer le modpack » d'un serveur de groupe : plan et transfert depuis un membre en ligne (canal de manifeste
//! et transfert de « Rejoindre », accord pour les mods inconnus), puis instance reçue liée au groupe.

use std::sync::Arc;

use core_lib::guest;
use core_lib::instance::InstanceKind;
use core_lib::manifest::pack_pin_hash;
use core_lib::types::{HearthCard, HearthMemberLite, Manifest};
use p2p_lib::hearth::model::GroupId;
use serde::Serialize;
use tauri::State;

use crate::commands_hearth::{gid, key};
use crate::commands_join::{Finish, JoinPlan, PackSource};
use crate::hearth::key_hex;
use crate::state::AppState;

/// Plan d'installation du modpack d'un groupe : le membre qui l'envoie et ce qui sera reçu.
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct HearthPackPlan {
    pub from: HearthMemberLite,
    pub plan: JoinPlan,
}

const NOBODY: &str = "Aucun membre en ligne n'a le modpack du groupe : réessaie quand l'un d'eux est connecté.";
const NO_ANSWER: &str = "Aucun membre en ligne n'a pu envoyer le modpack du groupe. Réessaie dans un instant.";
const MISMATCH: &str =
    "Le modpack reçu ne correspond pas à celui du groupe : réessaie, ou demande au groupe de vérifier son modpack.";

/// Membres à qui demander le modpack : celui qui héberge la partie en cours d'abord, puis les autres membres en ligne ;
/// jamais moi.
pub fn candidates(host: Option<&HearthMemberLite>, online: &[HearthMemberLite], me: &str) -> Vec<HearthMemberLite> {
    let mut out: Vec<HearthMemberLite> = Vec::new();
    for m in host.into_iter().chain(online) {
        if m.public_key != me && !out.iter().any(|o| o.public_key == m.public_key) {
            out.push(m.clone());
        }
    }
    out
}

impl AppState {
    /// Groupe dont le modpack manque sur ce PC (sinon, rien à installer).
    fn pack_missing(&self, id: &str) -> Result<(GroupId, HearthCard), String> {
        self.hearth.require_enabled()?;
        let g = gid(id)?;
        let card = self.hearth.card(&g).ok_or("ce groupe n'existe plus")?;
        if card.instance_id.is_some() {
            return Err("Le modpack du groupe est déjà installé sur ce PC.".into());
        }
        Ok((g, card))
    }

    /// Cherche un membre en ligne qui a le modpack du groupe et rend son plan (à montrer avant `hearth_pack_install`).
    pub async fn hearth_pack_plan(&self, id: &str) -> Result<HearthPackPlan, String> {
        let (g, card) = self.pack_missing(id)?;
        let pin = self.hearth.require_state(&g)?.pack.manifest_hash;
        let members = candidates(card.host.as_ref(), &card.members_online, &key_hex(&self.hearth.me()));
        if members.is_empty() {
            return Err(NOBODY.into());
        }
        for m in members {
            let src =
                PackSource::Member { key: m.public_key.clone(), group: g.0, label: m.name.clone(), pin: pin.clone() };
            match self.plan_for(&src).await {
                Ok(plan) => return Ok(HearthPackPlan { from: m, plan }),
                Err(e) => tracing::info!("modpack du groupe {} non obtenu de {} : {e}", g.to_hex(), m.name),
            }
        }
        Err(NO_ANSWER.into())
    }

    /// Cherche parmi mes instances une qui a déjà le modpack du groupe (même Minecraft, même loader et version de loader,
    /// puis même empreinte) et la lie, sans transfert. Rend son nom, ou `None` s'il faut le recevoir d'un membre.
    pub async fn hearth_pack_link_local(&self, id: &str) -> Result<Option<String>, String> {
        let (g, _) = self.pack_missing(id)?;
        let pin = self.hearth.require_state(&g)?.pack;
        for inst in self.instances.list() {
            let own = self.instances.kind(&inst.id).ok() == Some(InstanceKind::Own);
            if !own || inst.minecraft != pin.minecraft || inst.loader != pin.loader {
                continue;
            }
            if self.pack_pin_of(&inst.id).await.is_ok_and(|p| p == pin) {
                // Le hachage prend du temps : un transfert a pu lier une instance, ou le groupe changer de modpack.
                let still =
                    self.hearth.instance_of(&g).is_none() && self.hearth.state(&g).is_some_and(|s| s.pack == pin);
                if !still {
                    return Ok(None);
                }
                self.hearth.set_instance(&g, Some(inst.id.clone()));
                return Ok(Some(inst.name));
            }
        }
        Ok(None)
    }

    /// Reçoit le modpack montré par `hearth_pack_plan` (`from`, `manifest_hash`) ; `accept_unknown` : la case de
    /// confiance. À la fin, l'instance reçue est liée au groupe si elle a bien le modpack épinglé par le groupe.
    pub async fn hearth_pack_install(
        self: &Arc<Self>,
        id: &str,
        from: &str,
        manifest_hash: &str,
        accept_unknown: bool,
    ) -> Result<(), String> {
        let (g, _) = self.pack_missing(id)?;
        let k = key(from)?;
        let st = self.hearth.require_state(&g)?;
        if k == self.hearth.me() || !st.members.contains(&k) {
            return Err("ce membre ne fait pas partie du groupe".into());
        }
        let src = PackSource::Member {
            key: key_hex(&k),
            group: g.0,
            label: self.hearth.name_of(&k),
            pin: st.pack.manifest_hash.clone(),
        };
        let finish: Finish = Box::new(move |app, instance, manifest| {
            Box::pin(async move { app.hearth_link_received(g, &instance, &manifest).await })
        });
        self.start_transfer(src, core_lib::instance::RAM_DEFAULT, manifest_hash, accept_unknown, Some(finish)).await
    }

    /// Lie au groupe l'instance reçue. Chaque fichier a été vérifié contre `manifest`, dont l'empreinte est comparée au
    /// modpack actuel du groupe (une mise à jour a pu arriver pendant le transfert) : pas besoin de rehacher l'instance.
    /// Un groupe relié entre-temps à une autre instance garde ce lien.
    async fn hearth_link_received(&self, g: GroupId, instance: &str, manifest: &Manifest) -> Result<(), String> {
        let Some(st) = self.hearth.state(&g) else {
            self.drop_unlinked_guest(Some(instance));
            return Err("Ce serveur de groupe n'existe plus sur ce PC.".into());
        };
        if self.hearth.instance_of(&g).is_some() {
            self.drop_unlinked_guest(Some(instance));
            return Ok(());
        }
        if pack_pin_hash(manifest) != st.pack.manifest_hash {
            tracing::warn!(
                "modpack reçu pour le groupe {} refusé : le groupe a changé de modpack pendant le transfert",
                g.to_hex()
            );
            self.drop_unlinked_guest(Some(instance));
            return Err(MISMATCH.into());
        }
        self.hearth.set_instance(&g, Some(instance.to_string()));
        Ok(())
    }

    /// Supprime une instance reçue pour un groupe (invitée, donc absente de la liste des instances) que plus aucun groupe
    /// n'utilise : après « Quitter », « Supprimer de ce PC », ou un modpack reçu refusé.
    pub(crate) fn drop_unlinked_guest(&self, instance: Option<&str>) {
        let Some(instance) = instance else { return };
        let linked = self.hearth.cards().iter().any(|c| c.instance_id.as_deref() == Some(instance));
        if !linked && self.instances.kind(instance).ok() == Some(InstanceKind::Guest) {
            let _ = guest::remove_guest_instance(&self.instances, instance, &self.store);
        }
    }
}

type S<'a> = State<'a, Arc<AppState>>;

/// Lie au groupe une de mes instances qui a déjà son modpack (même empreinte) ; rend son nom, ou `null` s'il faut le recevoir.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn hearth_pack_link_local(state: S<'_>, id: String) -> Result<Option<String>, String> {
    state.hearth_pack_link_local(&id).await
}

/// Cherche un membre en ligne qui a le modpack du groupe (`pack_missing`) et rend son plan de réception.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn hearth_pack_plan(state: S<'_>, id: String) -> Result<HearthPackPlan, String> {
    state.hearth_pack_plan(&id).await
}

/// Reçoit le modpack du groupe depuis le membre `from` (plan montré, case de confiance), puis lie l'instance au groupe.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn hearth_pack_install(
    state: S<'_>,
    id: String,
    from: String,
    manifest_hash: String,
    accept_unknown: bool,
) -> Result<(), String> {
    state.inner().hearth_pack_install(&id, &from, &manifest_hash, accept_unknown).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(k: &str, name: &str) -> HearthMemberLite {
        HearthMemberLite { public_key: k.into(), name: name.into(), online: true }
    }

    #[test]
    fn l_hote_d_abord_puis_les_membres_en_ligne_jamais_moi() {
        let online = [m("me", "Toi"), m("c", "Chloé"), m("b", "Bob")];
        let got: Vec<String> = candidates(Some(&m("b", "Bob")), &online, "me").into_iter().map(|x| x.name).collect();
        assert_eq!(got, ["Bob", "Chloé"]);
        assert!(candidates(Some(&m("me", "Toi")), &[m("me", "Toi")], "me").is_empty());
        assert!(candidates(None, &[], "me").is_empty());
    }
}
