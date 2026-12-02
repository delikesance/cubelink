//! Le bouton Jouer d'un serveur de groupe et ses variantes (docs/hearth.md § 3.4 et § 7) : une seule entrée,
//! [`AppState::hearth_play_intent`], un seul contrôle préalable ([`AppState::play_guard`]), une ronde fraîche, puis
//! `decide()`.
//!
//! Ordre au clic : ce PC héberge déjà (rouvrir le jeu), bail d'un autre (rejoindre, même pendant une fourche), fourche,
//! membre plus récent (rapatrier puis redécider), personne en ligne (confirmer), partie mal terminée (choisir), héberger.

use std::sync::Arc;

use p2p_lib::hearth::lease::Decision;
use p2p_lib::hearth::model::GroupId;
use p2p_lib::hearth::version::VersionId;
use p2p_lib::presence::PeerKey;

use crate::commands_hearth::gid;
use crate::hearth::{CONFIRM_HOST, EULA_REQUIRED, HOST_STEPS};
use crate::state::AppState;

/// Sans instance liée, rien ne se lance : le modpack s'installe depuis la carte.
pub const NO_PACK: &str =
    "Installe d'abord le modpack du groupe : bouton « Installer le modpack » sur la carte du serveur.";
const FORK: &str = "Deux versions du monde existent : choisis laquelle garder depuis la page du serveur.";
const RUNNING: &str = "le serveur de ce groupe tourne déjà";

/// Ce que fait Jouer, d'après la décision et l'état local.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Join(PeerKey),
    Fork,
    Sync(PeerKey),
    AskAlone,
    Unclean(PeerKey),
    Host,
}

/// Rejoindre passe avant la fourche (rejoindre ne touche pas au monde) ; héberger seul confirmé devient héberger.
fn step(d: Decision, fork: bool, confirmed: bool) -> Step {
    match d {
        Decision::Join(h) => Step::Join(h),
        _ if fork => Step::Fork,
        Decision::Sync(p) => Step::Sync(p),
        Decision::Blocked if confirmed => Step::Host,
        Decision::Blocked => Step::AskAlone,
        Decision::Unclean { holder, .. } => Step::Unclean(holder),
        Decision::Host => Step::Host,
    }
}

/// Ce que la personne a demandé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayIntent {
    /// Le bouton Jouer.
    Play,
    /// « Jouer depuis la version précédente » : la dernière version n'est disponible nulle part.
    FromPrevious,
    /// « Jouer depuis cette version » dans l'historique.
    FromVersion(VersionId),
    /// Après une partie mal terminée : depuis son point de reprise (`checkpoint`) ou depuis la dernière version.
    Resume { checkpoint: bool },
}

impl AppState {
    /// Contrôle commun à toutes les entrées : Hearth actif, groupe connu, compte connecté, instance liée.
    async fn play_guard(&self, id: &str) -> Result<(GroupId, String), String> {
        self.hearth.require_enabled()?;
        let g = gid(id)?;
        self.hearth.require_state(&g)?;
        if self.auth_status_refresh().await.is_none() {
            return Err("connectez-vous avant de lancer le jeu".into());
        }
        let instance = self.hearth.instance_of(&g).ok_or(NO_PACK)?;
        Ok((g, instance))
    }

    /// L'unique entrée du lancement d'un serveur de groupe.
    pub async fn hearth_play_intent(self: &Arc<Self>, id: &str, intent: PlayIntent) -> Result<(), String> {
        let (g, instance) = self.play_guard(id).await?;
        let rt = self.hearth.clone();
        // Mon propre serveur tourne encore : Jouer rouvre simplement mon jeu, les autres intentions n'ont pas de sens.
        if let Some(a) = rt.active(&g) {
            if intent != PlayIntent::Play {
                return Err(RUNNING.into());
            }
            self.close_same_instance_game(&instance).await?;
            return self.hearth_launch_client(g, &instance, a.port(), true).await;
        }
        if !rt.try_begin_play(&g, HOST_STEPS) {
            return Err("un lancement de ce serveur est déjà en cours".into());
        }
        let r = match intent {
            PlayIntent::Play => self.play_decided(g, &instance).await,
            PlayIntent::FromPrevious => self.play_from_previous(g, &instance).await,
            PlayIntent::FromVersion(v) => self.play_from_version(g, &instance, v).await,
            PlayIntent::Resume { checkpoint } => self.play_resume(g, &instance, checkpoint).await,
        };
        rt.settle_confirmation(&g, &r);
        if r.is_err() {
            rt.set_play(&g, None);
        }
        r
    }

    pub async fn hearth_play(self: &Arc<Self>, id: &str) -> Result<(), String> {
        self.hearth_play_intent(id, PlayIntent::Play).await
    }

    pub async fn hearth_play_from_previous(self: &Arc<Self>, id: &str) -> Result<(), String> {
        self.hearth_play_intent(id, PlayIntent::FromPrevious).await
    }

    pub async fn hearth_play_from_version(self: &Arc<Self>, id: &str, version_id: &str) -> Result<(), String> {
        let v = VersionId::from_hex(version_id).ok_or("identifiant de version invalide")?;
        self.hearth_play_intent(id, PlayIntent::FromVersion(v)).await
    }

    /// Choix après une partie mal terminée : `wait` (rien), `checkpoint` ou `last`.
    pub async fn hearth_unclean_choice(self: &Arc<Self>, id: &str, choice: &str) -> Result<(), String> {
        let checkpoint = match choice {
            "wait" => return Ok(()),
            "checkpoint" => true,
            "last" => false,
            _ => return Err("choix inconnu".into()),
        };
        self.hearth_play_intent(id, PlayIntent::Resume { checkpoint }).await
    }

    /// Jouer : ronde Hello, puis la décision (au plus 3 rapatriements avant d'abandonner).
    async fn play_decided(self: &Arc<Self>, g: GroupId, instance: &str) -> Result<(), String> {
        let rt = self.hearth.clone();
        let mut waited_for = None;
        for _ in 0..3 {
            let round = rt.probe_round(g).await;
            let decision = rt.decision_for(&g, &round).ok_or("ce groupe n'existe plus")?;
            match step(decision, rt.is_fork(&g), rt.confirmation_pending(&g)) {
                Step::Join(holder) => return self.hearth_join(g, instance, holder).await,
                Step::Fork => return Err(FORK.into()),
                Step::Sync(peer) => {
                    waited_for = Some(peer);
                    rt.pull_from(g, peer).await?;
                    // Tout ce que ce membre annonce : sa tête n'a pas forcément encore son contenu.
                    let versions: Vec<_> =
                        rt.announced_by(&g, &peer).iter().filter_map(|id| rt.version(&g, id)).collect();
                    let versions = if versions.is_empty() { rt.heads_of(&g).unwrap_or_default() } else { versions };
                    for v in versions {
                        rt.fetch_version_user(g, &v, Some(peer)).await?;
                    }
                }
                // Héberger seul demande une confirmation explicite (docs/hearth.md § 1) ; une partie mal terminée d'un
                // membre absent est nommée, car sa fin publiée plus tard fera une fourche.
                Step::AskAlone => {
                    let clean = |s: String| s.replace(['|', ';'], " ");
                    let names: Vec<String> = round.unreachable.iter().map(|k| clean(rt.name_of(k))).collect();
                    let unclean =
                        rt.unclean_holder(&g).map(|k| format!("|{}", clean(rt.name_of(&k)))).unwrap_or_default();
                    return Err(format!("{CONFIRM_HOST}|alone|{}{unclean}", names.join(";")));
                }
                Step::Unclean(holder) => {
                    let name = rt.name_of(&holder);
                    return Err(format!("La partie de {name} ne s'est pas terminée proprement : choisis comment reprendre depuis la carte du serveur."));
                }
                Step::Host => return self.hearth_host(g, instance, None).await,
            }
        }
        let who = waited_for.map(|k| rt.name_of(&k)).unwrap_or_else(|| "un membre".into());
        Err(format!("Le monde de {who} n'a pas fini d'arriver : réessaie dans un instant."))
    }

    /// La dernière version n'est disponible nulle part : repartir de la dernière version complète ici.
    async fn play_from_previous(self: &Arc<Self>, g: GroupId, instance: &str) -> Result<(), String> {
        let rt = self.hearth.clone();
        if rt.is_fork(&g) {
            return Err(FORK.into());
        }
        let head = rt.head(&g).ok_or("aucune version connue pour repartir")?;
        if rt.world_complete(&head) || rt.online_member_has_world(&g, &head).await {
            return Err("Le monde de la dernière version est de nouveau disponible : clique sur Jouer.".into());
        }
        let prev = rt
            .complete_head(&g)
            .ok_or("aucune version complète sur ce PC pour repartir : il faut attendre l'auteur")?;
        self.hearth_host(g, instance, Some(prev.id())).await
    }

    /// Repartir d'une version complète choisie dans l'historique (qui devient une branche si ce n'est pas la dernière).
    async fn play_from_version(self: &Arc<Self>, g: GroupId, instance: &str, vid: VersionId) -> Result<(), String> {
        let rt = self.hearth.clone();
        if rt.is_fork(&g) {
            return Err(FORK.into());
        }
        let v = rt.version(&g, &vid).ok_or("cette version n'existe plus")?;
        if !rt.world_complete(&v) {
            return Err(format!(
                "Le contenu de la version {} n'est plus sur ce PC : elle ne peut pas servir de départ.",
                v.header.number
            ));
        }
        if rt.head(&g).is_some_and(|h| h.id() == vid) {
            return Err("C'est déjà la version actuelle : clique sur Jouer.".into());
        }
        self.hearth_host(g, instance, Some(vid)).await
    }

    /// Reprise après une partie mal terminée, décidée sur une ronde fraîche (pas sur le cache).
    async fn play_resume(self: &Arc<Self>, g: GroupId, instance: &str, checkpoint: bool) -> Result<(), String> {
        let rt = self.hearth.clone();
        let round = rt.probe_round(g).await;
        let Some(Decision::Unclean { holder, last_checkpoint }) = rt.decision_for(&g, &round) else {
            // Le membre est revenu (sa fin de partie est réglée chez lui) : « dernière version » devient un simple Jouer ;
            // un point de reprise choisi n'est jamais remplacé en silence par la dernière version.
            if checkpoint {
                return Err("Cette partie n'est plus à reprendre : clique sur Jouer.".into());
            }
            return self.play_decided(g, instance).await;
        };
        let base = if checkpoint { Some(last_checkpoint.ok_or("aucun point de reprise n'est connu")?) } else { None };
        // L'EULA d'abord : après la boîte du contrat, l'écran relance ce même choix, qui doit retrouver la partie à reprendre.
        if !rt.eula_accepted() {
            return Err(EULA_REQUIRED.into());
        }
        rt.revoke_lease(&g, &holder);
        if let Some(b) = base {
            // Le point de reprise doit être rapatrié avant d'en repartir.
            let v = rt.version(&g, &b).ok_or("le point de reprise est introuvable")?;
            rt.fetch_version_user(g, &v, None).await?;
        }
        self.hearth_host(g, instance, base).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const B: PeerKey = [2; 32];

    #[test]
    fn rejoindre_passe_avant_la_fourche_qui_bloque_le_reste() {
        assert_eq!(step(Decision::Join(B), true, false), Step::Join(B));
        assert_eq!(step(Decision::Host, true, false), Step::Fork);
        assert_eq!(step(Decision::Sync(B), true, false), Step::Fork);
        assert_eq!(step(Decision::Blocked, true, true), Step::Fork);
    }

    #[test]
    fn heberger_seul_seulement_apres_confirmation() {
        assert_eq!(step(Decision::Blocked, false, false), Step::AskAlone);
        assert_eq!(step(Decision::Blocked, false, true), Step::Host);
        assert_eq!(step(Decision::Unclean { holder: B, last_checkpoint: None }, false, true), Step::Unclean(B));
        assert_eq!(step(Decision::Sync(B), false, false), Step::Sync(B));
        assert_eq!(step(Decision::Host, false, false), Step::Host);
    }
}
