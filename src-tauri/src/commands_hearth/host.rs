//! Héberger ou rejoindre un serveur de groupe : lancement du jeu, tunnel, suivi et export solo.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use core_lib::hearth::server::{ram_pressure_warning, server_ram_mb};
use core_lib::types::{HearthExport, HearthHostPrompt, HearthRamWarning, Instance};
use p2p_lib::hearth::model::GroupId;
use p2p_lib::hearth::version::VersionId;
use p2p_lib::presence::PeerKey;

use super::gid;
use crate::error::{sanitize, user_msg};
use crate::hearth::{key_hex, Begin, HostParams, Play, EULA_REQUIRED, HOST_STEPS, JOIN_STEPS};
use crate::state::AppState;

impl AppState {
    /// « Héberger quand même » : la personne a lu l'avertissement d'une erreur `confirm_host|…` (docs/hearth.md § 1). La
    /// confirmation vaut 2 minutes pour **une** prise du bail ; l'écran relance ensuite la commande qui avait été refusée.
    pub fn hearth_confirm_host(&self, id: &str) -> Result<(), String> {
        self.hearth.require_enabled()?;
        let g = gid(id)?;
        self.hearth.require_state(&g)?;
        self.hearth.grant_confirmation(&g);
        Ok(())
    }

    /// « Exporter en monde solo » (docs/hearth.md § 8) : copie une version complète du monde du groupe dans les mondes de
    /// l'instance liée, sous « <groupe> (export du groupe) », avec ton joueur remis dedans. Sans `version_id` : la version
    /// actuelle, ou la dernière complète sur ce PC.
    pub async fn hearth_export_solo(
        self: &Arc<Self>,
        id: &str,
        version_id: Option<&str>,
    ) -> Result<HearthExport, String> {
        self.hearth.require_enabled()?;
        let g = gid(id)?;
        let rt = self.hearth.clone();
        rt.require_state(&g)?;
        let version =
            version_id.map(|v| VersionId::from_hex(v).ok_or("identifiant de version invalide")).transpose()?;
        let instance =
            rt.instance_of(&g).ok_or("Choisis d'abord l'instance de ce groupe : l'export s'écrit dans ses mondes.")?;
        let saves = self.instances.game_dir(&instance).map_err(|e| user_msg(&e))?.join("saves");
        let uuid = self.auth_status().map(|p| core_lib::auth::accounts::profile_uuid(&p).to_string());
        rt.export_solo(g, version, &saves, uuid).await
    }

    /// Ferme le jeu en cours s'il s'agit de la même instance (par exemple après une passation, le client est resté au menu).
    pub(crate) async fn close_same_instance_game(self: &Arc<Self>, instance: &str) -> Result<(), String> {
        match self.game_current() {
            Some(cur) if cur == instance => {
                let title = self.instances.get(instance).map(|i| i.name).unwrap_or_default();
                self.close_game_for_switch(&title).await
            }
            Some(_) => Err("un autre jeu est déjà ouvert : ferme-le d'abord".into()),
            None => Ok(()),
        }
    }

    /// Rejoint la partie de `holder` : tunnel vers son serveur, puis le jeu en `--quickPlayMultiplayer`.
    pub(crate) async fn hearth_join(
        self: &Arc<Self>,
        g: GroupId,
        instance: &str,
        holder: PeerKey,
    ) -> Result<(), String> {
        let rt = self.hearth.clone();
        rt.set_play(&g, Some(Play::Launching { steps: JOIN_STEPS, index: 0 }));
        self.hearth_check_pack(&g, instance).await?;
        self.close_same_instance_game(instance).await?;
        // Le titulaire prépare encore son serveur (installation, démarrage d'un gros pack) : on attend qu'il soit prêt.
        rt.wait_ready(&g, &holder).await?;
        let port = match self.backend().hearth_open_tunnel(key_hex(&holder)).await {
            Ok(port) => {
                rt.service_ok(&g, &holder);
                port
            }
            Err(e) => {
                // Preuve de service : un bail annoncé sans serveur derrière ne bloque pas le groupe plus de quelques minutes.
                rt.service_failed(&g, &holder);
                return Err(sanitize(&e));
            }
        };
        rt.set_play(&g, Some(Play::Launching { steps: JOIN_STEPS, index: 1 }));
        if let Err(e) = rt.launcher().launch(self, instance, port).await {
            self.backend().join_close_tunnel().await;
            return Err(e);
        }
        rt.set_play(&g, Some(Play::Joined { holder }));
        self.hearth_watch(g, instance.to_string(), false);
        Ok(())
    }

    /// Démarre le serveur sur ce PC et y connecte le jeu. `base` : version de départ imposée (reprise après une partie
    /// mal terminée), sinon la tête.
    pub(crate) async fn hearth_host(
        self: &Arc<Self>,
        g: GroupId,
        instance: &str,
        base: Option<VersionId>,
    ) -> Result<(), String> {
        let rt = self.hearth.clone();
        if !rt.eula_accepted() {
            return Err(EULA_REQUIRED.into());
        }
        let inst: Instance = self.instances.get(instance).map_err(|e| user_msg(&e))?;
        let game_dir = self.instances.game_dir(instance).map_err(|e| user_msg(&e))?;
        rt.set_play(&g, Some(Play::Launching { steps: HOST_STEPS, index: 0 }));
        self.hearth_check_pack(&g, instance).await?;
        let head = match base {
            Some(id) => Some(rt.version(&g, &id).ok_or("la version de départ est introuvable")?),
            None => rt.head(&g),
        };
        // La tête est connue (en-tête) mais personne de joignable n'en a le contenu : on le dit avant de prendre le bail, au
        // lieu d'annoncer « le serveur démarre » puis d'échouer. L'écran propose d'attendre l'auteur ou de repartir de la
        // dernière version complète (`hearth_play_from_previous`).
        if base.is_none() {
            // `world_complete` est l'ensemble en mémoire, rempli en tâche de fond au démarrage : on regarde aussi le disque.
            if let Some(h) = head.as_ref().filter(|h| !rt.world_complete(h)) {
                if !rt.world_on_disk_complete(h).await && !rt.online_member_has_world(&g, h).await {
                    return Err(rt.head_unavailable_error(&g, h));
                }
            }
        }
        let tip = head.as_ref().map(|h| (h.id(), h.header.number));
        // Premier temps du bail : les autres membres voient « le serveur démarre » dès maintenant, et non seulement à la
        // fin de l'installation (de 2 à 6 minutes pour un gros pack). Un membre déjà en train de démarrer, ou dont le
        // serveur est prêt, garde la main.
        // Le bail se prend en deux phases (claim puis annonce) : un bail seulement « au mieux » (pas de majorité) demande une
        // confirmation (un second « Jouer »), et un concurrent qui a la main se rejoint.
        match rt.begin_starting(g, tip).await? {
            Begin::Hosting => {}
            Begin::Join(holder) => return self.hearth_join(g, instance, holder).await,
        }
        let started = self.hearth_host_start(g, instance, &inst, &game_dir, head.as_ref(), tip).await;
        match started {
            Ok(Some(holder)) => self.hearth_join(g, instance, holder).await,
            Ok(None) => Ok(()),
            Err(e) => {
                // Le serveur n'a pas démarré : le bail `Starting` est relâché pour que personne n'attende un serveur qui ne vient pas.
                rt.end_starting(g).await;
                Err(e)
            }
        }
    }

    /// Prépare le monde, démarre le serveur sous le bail `Starting`, le passe en `Ready` et y ouvre le jeu. `Some(holder)` :
    /// un autre membre a gardé la main, ce serveur-ci est abandonné et il faut rejoindre `holder`.
    pub(super) async fn hearth_host_start(
        self: &Arc<Self>,
        g: GroupId,
        instance: &str,
        inst: &Instance,
        game_dir: &Path,
        head: Option<&p2p_lib::hearth::version::SignedVersion>,
        tip: Option<(VersionId, u64)>,
    ) -> Result<Option<PeerKey>, String> {
        let rt = self.hearth.clone();
        rt.prepare_world(g, head).await?;
        rt.set_play(&g, Some(Play::Launching { steps: HOST_STEPS, index: 1 }));
        let settings = self.settings_get();
        // Le serveur et le jeu partagent la mémoire de ce PC : le serveur reçoit sa propre part, pas celle du jeu.
        let client_mb = self.launch_ram_mb(inst);
        let physical_mb = core_lib::sysmem::physical_memory_mb();
        let ram_mb = server_ram_mb(client_mb, physical_mb);
        eprintln!("[cubelink] mémoire : jeu {client_mb} Mo, serveur {ram_mb} Mo, PC {physical_mb:?} Mo");
        if let Some(message) = ram_pressure_warning(client_mb, ram_mb, physical_mb) {
            // Non bloquant : le serveur démarre quand même.
            let name = rt.state(&g).map(|s| s.name).unwrap_or_default();
            rt.emit_json("hearth://ram_warning", &HearthRamWarning { group_id: g.to_hex(), name, message });
        }
        let params = HostParams {
            instance_id: instance.to_string(),
            minecraft: inst.minecraft.clone(),
            loader: inst.loader.clone(),
            mods_src: game_dir.join("mods"),
            ram_mb,
            java_override: settings.java_path.as_deref().map(PathBuf::from),
            java_root: self.paths.java.clone(),
        };
        let active = rt.start_server(g, params, tip).await?;
        // L'accès des membres s'ouvre **avant** d'annoncer le bail `Ready` : un membre qui rejoint dès l'annonce (cas du
        // candidat qui a cédé) ne doit pas trouver le tunnel fermé. `abort_hosting` le referme si on perd le départage.
        let st = match rt.require_state(&g) {
            Ok(st) => st,
            Err(e) => {
                // Groupe supprimé entre-temps : on ne laisse pas de serveur orphelin.
                rt.abort_hosting(g).await;
                return Err(e);
            }
        };
        self.access.allow_members(g, st.members.iter().copied().filter(|k| *k != rt.me()));
        let port = active.port();
        self.backend().host_set_world_port(port);
        if let Some(holder) = rt.announce_lease(&active).await {
            // Un autre bail l'emporte (serveur prêt avant le nôtre, version de départ plus avancée, ou plus petite clé).
            self.backend().host_set_world_port(0);
            rt.abort_hosting(g).await;
            return Ok(Some(holder));
        }
        rt.run_hosting(&active);
        // Les membres atteignent le serveur par le tunnel ; le modpack leur est servi par `hearth_pack_serve`.
        rt.set_play(&g, Some(Play::Launching { steps: HOST_STEPS, index: 2 }));
        if let Err(e) = rt.launcher().launch(self, instance, port).await {
            self.hearth_stop_inner(g).await;
            return Err(e);
        }
        rt.set_play(&g, None);
        self.hearth_watch(g, instance.to_string(), true);
        Ok(None)
    }

    /// Ouvre mon jeu sur mon propre serveur (qui tourne déjà).
    pub(crate) async fn hearth_launch_client(
        self: &Arc<Self>,
        g: GroupId,
        instance: &str,
        port: u16,
        hosting: bool,
    ) -> Result<(), String> {
        self.hearth.launcher().launch(self, instance, port).await?;
        self.hearth_watch(g, instance.to_string(), hosting);
        Ok(())
    }

    /// Surveille la fin du jeu lancé pour ce groupe : l'état « lancement » tombe, et l'hôte décide du serveur.
    pub(super) fn hearth_watch(self: &Arc<Self>, g: GroupId, instance: String, hosting: bool) {
        let st = self.clone();
        crate::hearth::spawn(async move {
            // Le verrou de jeu est pris avant le retour de `launch_with` : une disparition est une vraie fin de partie.
            while st.game_current().as_deref() == Some(instance.as_str()) {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            if matches!(st.hearth.play_of(&g), Some(Play::Joined { .. })) {
                st.hearth.set_play(&g, None);
            }
            if hosting {
                st.hearth_host_client_exited(g).await;
            }
        });
    }

    /// Mon jeu s'est fermé : le serveur continue seul (réglage), passe la main (d'autres jouent) ou s'arrête.
    pub(super) async fn hearth_host_client_exited(self: &Arc<Self>, g: GroupId) {
        let rt = self.hearth.clone();
        let Some(active) = rt.active(&g) else { return };
        if rt.keep_background(&g) {
            rt.emit_state();
            return;
        }
        // Le serveur écrit « left the game » un instant après la fermeture du jeu.
        tokio::time::sleep(Duration::from_secs(2)).await;
        let players = active.players();
        if players > 0 {
            let name = rt.state(&g).map(|s| s.name).unwrap_or_default();
            rt.emit_json("hearth://host_prompt", &HearthHostPrompt { group_id: g.to_hex(), name, players });
            rt.emit_state();
            return;
        }
        self.hearth_stop_inner(g).await;
    }
}
