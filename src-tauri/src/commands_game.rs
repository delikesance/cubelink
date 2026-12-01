//! Commandes de gestion d'instance : arrêt du jeu, suppression, paramètres, dossier, logs.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use core_lib::types::Instance;
use serde::Serialize;
use tauri::State;

use crate::commands_instances::valid_id;
use crate::error::user_msg;
use crate::state::{lock, AppState};
use core_lib::launch_run::LaunchPhase;

/// Taille max renvoyée par `instances_logs`.
pub const MAX_LOG_BYTES: u64 = 512 * 1024;
/// Les lignes de sortie du jeu sont regroupées : 10 évènements `launch://log` par seconde au plus.
pub const LOG_FLUSH_EVERY: Duration = Duration::from_millis(100);
/// Borne d'un lot (lignes les plus anciennes abandonnées au-delà).
const MAX_BATCH_LINES: usize = 500;
const MAX_LINE_CHARS: usize = 4000;

#[derive(Serialize)]
struct LogEvent<'a> {
    id: &'a str,
    line: &'a str,
}

/// Accumule les lignes du jeu entre deux envois.
#[derive(Default)]
pub struct LogBatcher {
    lines: Vec<String>,
}

impl LogBatcher {
    pub fn push(&mut self, line: &str) {
        if self.lines.len() >= MAX_BATCH_LINES {
            self.lines.remove(0);
        }
        let l = if line.chars().count() > MAX_LINE_CHARS {
            line.chars().take(MAX_LINE_CHARS).collect()
        } else {
            line.to_string()
        };
        self.lines.push(l);
    }

    /// Lignes accumulées, jointes par `\n` ; `None` si vide.
    pub fn take(&mut self) -> Option<String> {
        if self.lines.is_empty() {
            return None;
        }
        let out = self.lines.join("\n");
        self.lines.clear();
        Some(out)
    }
}

/// Fin du fichier (max `max` octets), coupée sur une ligne entière.
pub fn tail_file(path: &Path, max: u64) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    let start = len.saturating_sub(max);
    f.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    f.take(max).read_to_end(&mut buf)?;
    if start > 0 {
        // Premier morceau probablement coupé en milieu de ligne : on le jette.
        match buf.iter().position(|&b| b == b'\n') {
            Some(i) => buf.drain(..=i).for_each(drop),
            None => buf.clear(),
        }
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn check_id(id: &str) -> Result<(), String> {
    if valid_id(id) {
        Ok(())
    } else {
        Err("identifiant d'instance invalide".into())
    }
}

impl AppState {
    pub(crate) fn emit_logs(&self, id: &str, batch: &mut LogBatcher) {
        if let Some(line) = batch.take() {
            self.emit_event("launch://log", &LogEvent { id, line: &line });
        }
    }

    /// Arrête le jeu de cette instance. L'évènement `launch://state` passe à `exited` via la boucle de lancement.
    pub async fn instances_kill(&self, id: &str) -> Result<(), String> {
        check_id(id)?;
        let handle = {
            let h = lock(&self.game_handle);
            match h.as_ref() {
                Some((gid, g)) if gid == id => Some(g.clone()),
                _ => None,
            }
        };
        match handle {
            Some(g) => g.kill().await.map_err(|e| user_msg(&e)),
            // Préparation en cours (téléchargements, Java) : on lève le drapeau ; la tâche de lancement s'arrête et émet `exited`.
            None => {
                let flag = lock(&self.launch_cancel).as_ref().filter(|(gid, _)| gid == id).map(|(_, f)| f.clone());
                let Some(flag) = flag else { return Err("cette instance n'est pas en cours d'exécution".into()) };
                if !flag.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    self.emit_state(id, LaunchPhase::Preparing, Some("Annulation en cours…".into()));
                }
                // Le jeu a pu être posé entre la lecture de `game_handle` et la levée du drapeau : la boucle de lancement a alors
                // lu le drapeau avant nous. On relit le handle et on arrête le jeu nous-mêmes (un second arrêt est sans effet).
                let started = lock(&self.game_handle).as_ref().filter(|(gid, _)| gid == id).map(|(_, g)| g.clone());
                if let Some(g) = started {
                    let _ = g.kill().await;
                }
                Ok(())
            }
        }
    }

    pub fn instances_delete(&self, id: &str) -> Result<(), String> {
        check_id(id)?;
        if lock(&self.game).as_deref() == Some(id) {
            return Err("impossible de supprimer une instance en cours de lancement ou de jeu".into());
        }
        self.instances.delete(id).map_err(|e| user_msg(&e))?;
        // Nettoyage best effort ; les fichiers du magasin partagé restent au GC.
        let _ = std::fs::remove_dir_all(self.paths.logs.join(id));
        let _ = std::fs::remove_dir_all(self.paths.natives.join(id));
        Ok(())
    }

    pub fn instances_update(
        &self,
        id: &str,
        name: Option<String>,
        ram_mb: Option<u32>,
        java_path: Option<String>,
        jvm_args: Option<String>,
        wrapper: Option<String>,
    ) -> Result<Instance, String> {
        check_id(id)?;
        self.instances
            .update(id, name.as_deref(), ram_mb, java_path.as_deref(), jvm_args.as_deref(), wrapper.as_deref())
            .map_err(|e| user_msg(&e))
    }

    pub fn instances_open_folder(&self, id: &str) -> Result<(), String> {
        check_id(id)?;
        self.instances.get(id).map_err(|e| user_msg(&e))?;
        let dir = self.instances.game_dir(id).map_err(|e| user_msg(&e))?;
        std::fs::create_dir_all(&dir).map_err(|_| "impossible de créer le dossier de jeu".to_string())?;
        if crate::test_hooks::hooks().test_mode {
            return Ok(());
        }
        let program = if cfg!(windows) {
            "explorer"
        } else if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        std::process::Command::new(program)
            .arg(&dir)
            .spawn()
            .map(|_| ())
            .map_err(|_| "impossible d'ouvrir le dossier".to_string())
    }

    /// Fin du dernier log (`latest.log`, sinon sa rotation `.old`) ; chaîne vide s'il n'y en a pas.
    pub fn instances_logs(&self, id: &str) -> Result<String, String> {
        check_id(id)?;
        let dir = self.paths.logs.join(id);
        for name in ["latest.log", "latest.log.old"] {
            let p = dir.join(name);
            if p.is_file() {
                return tail_file(&p, MAX_LOG_BYTES).map_err(|_| "impossible de lire les logs".to_string());
            }
        }
        Ok(String::new())
    }
}

/// Délai maximal pour que le jeu en cours se ferme (kill propre 5 s, puis forcé).
pub const GAME_STOP_TIMEOUT: Duration = Duration::from_secs(30);
/// Fermeture propre d'un jeu dans la zone integree : on laisse le temps d'enregistrer un gros monde, sans jamais forcer.
pub const STAGE_CLOSE_TIMEOUT: Duration = Duration::from_secs(180);
/// Délai maximal du téléchargement du monde d'un ami avant d'abandonner l'attente.
const JOIN_WAIT_TIMEOUT: Duration = Duration::from_secs(2 * 3600);

impl AppState {
    /// Ferme le jeu en cours (s'il y en a un) et attend la libération du verrou `game` (fin de la tâche de jeu,
    /// après l'événement `launch://state` `exited`). Un jeu encore en préparation est attendu puis fermé.
    pub async fn stop_game_and_wait(&self, timeout: Duration) -> Result<(), String> {
        let deadline = tokio::time::Instant::now() + timeout;
        let mut killed = false;
        let mut retry_at = tokio::time::Instant::now();
        loop {
            let Some(id) = lock(&self.game).clone() else { return Ok(()) };
            let now = tokio::time::Instant::now();
            if !killed && now >= retry_at {
                let has_handle = lock(&self.game_handle).as_ref().is_some_and(|(g, _)| *g == id);
                if has_handle {
                    match self.instances_kill(&id).await {
                        Ok(()) => killed = true,
                        // Le jeu a pu se terminer entre-temps : la boucle le constate. Sinon on réessaie.
                        Err(_) => retry_at = now + Duration::from_millis(500),
                    }
                }
            }
            if now >= deadline {
                return Err("le jeu ne se ferme pas : fermez-le à la main puis réessayez".into());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Ferme le jeu en cours avant de lancer `next_title`. Avec la zone de jeu integree : fermeture PROPRE (comme la croix de la
    /// fenetre : le monde est quitte et enregistre, Java s'arrete tout seul), barre de chargement de 0 a 50 %, jamais de kill ;
    /// si le jeu ne s'est pas ferme dans `STAGE_CLOSE_TIMEOUT`, on renonce et le jeu reste ouvert. Sinon (jeu lance hors de la
    /// zone integree, ou sorti d'elle par un repli) : `stop_game_and_wait`.
    pub async fn close_game_for_switch(&self, next_title: &str) -> Result<(), String> {
        let attached = self.stage.staged() && lock(&self.game_handle).is_some();
        if !attached {
            return self.stop_game_and_wait(GAME_STOP_TIMEOUT).await;
        }
        // Le rideau de changement de modpack attend le lancement suivant pour finir sa barre : il n'est ferme que si ce
        // lancement ira lui aussi dans la zone integree (reglage coupe entre-temps : fermeture propre, sans rideau en attente).
        let curtain = self.stage.available();
        // Lu AVANT `begin_close` : le jeu en cours a-t-il deja ete montre au joueur ?
        let loading = !self.stage.revealed();
        if curtain {
            self.stage.begin_close(next_title);
        } else {
            self.stage.note("changement de modpack : le jeu suivant s'ouvrira dans sa propre fenetre, pas de rideau");
        }
        if loading {
            // Jeu encore en chargement : il n'a pas de fenetre a qui demander de se fermer (la demande serait ignoree jusqu'au
            // delai) et aucun monde ouvert. Il est arrete net, le rideau reste ferme pour le jeu suivant.
            self.kill_loading_game("changement de modpack pendant le chargement").await;
        } else {
            self.stage.request_close();
        }
        let deadline = tokio::time::Instant::now() + STAGE_CLOSE_TIMEOUT;
        while lock(&self.game).is_some() {
            if tokio::time::Instant::now() >= deadline {
                if curtain {
                    self.stage.cancel_close();
                }
                return Err(
                    "le jeu ne s'est pas fermé à temps (il n'a pas été forcé) : fermez-le depuis le jeu puis réessayez"
                        .into(),
                );
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok(())
    }

    /// Arrete tout de suite le jeu de la zone integree s'il n'a jamais ete revele (rideau jamais ouvert sur lui : aucun monde
    /// n'a pu etre ouvert, rien a enregistrer). Vrai s'il y avait un tel jeu.
    pub async fn kill_loading_game(&self, why: &str) -> bool {
        if !self.stage.staged() || self.stage.revealed() {
            return false;
        }
        let Some((id, game)) = lock(&self.game_handle).clone() else { return false };
        self.stage.note(&format!(
            "{why} : jeu {id} arrete tout de suite (processus {}, jamais revele, aucun monde ouvert)",
            game.pid
        ));
        game.kill_now().await;
        true
    }

    /// La fermeture de la fenetre du launcher est demandee (appel synchrone, depuis le gestionnaire de fenetre). Des cet
    /// instant plus aucun jeu ne demarre et le rideau ne s'ouvre plus. Vrai : il reste un jeu a arreter, la fenetre doit
    /// rester ouverte le temps de `quit_game` ; faux : le launcher peut se fermer tout de suite (pas de jeu, jeu dans sa
    /// propre fenetre qui continue sans lui, ou simple preparation sans processus).
    pub fn quit_requested(&self) -> bool {
        let starting = self.quit.begin_quit();
        self.stage.forbid_reveal();
        let staged = self.stage.staged();
        let running = lock(&self.game_handle).is_some();
        if staged && !running && !starting {
            self.stage.note("fermeture du launcher pendant la preparation du jeu : lancement abandonne");
        }
        starting || (staged && running)
    }

    /// Annule [`Self::quit_requested`] une fois le jeu arrete, quand la fenetre est seulement masquee (Cubelink reste en fond).
    pub fn cancel_quit(&self) {
        self.quit.cancel_quit();
        self.stage.allow_reveal();
    }

    /// Arrete le jeu de la zone integree avant la sortie du launcher. Jamais revele (chargement) : tue tout de suite. Deja
    /// revele : fermeture propre (le monde s'enregistre), forcee seulement apres `grace`, et le journal le dit.
    pub async fn quit_game(&self, grace: Duration) {
        // Un demarrage de processus engage se termine d'abord (voir `QuitGate`) : il s'arrete de lui-meme, ou le jeu est suivi.
        let gate = tokio::time::Instant::now() + Duration::from_secs(10);
        while self.quit.spawning() && tokio::time::Instant::now() < gate {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        if self.stage.staged() {
            if self.kill_loading_game("fermeture du launcher pendant le chargement du jeu").await {
                self.wait_game_gone(Duration::from_secs(2)).await;
                return self.stage.flush_log();
            }
            // Copie sortie du verrou avant toute attente.
            let handle = lock(&self.game_handle).clone();
            if let Some((id, game)) = handle {
                self.stage.note("fermeture du launcher : fermeture propre du jeu rattache");
                self.stage.request_close();
                if !self.wait_game_gone(grace).await {
                    self.stage.note(&format!(
                        "fermeture du launcher : le jeu {id} ne s'est pas ferme en {} s, arret force (processus {})",
                        grace.as_secs(),
                        game.pid
                    ));
                    game.kill_now().await;
                    self.wait_game_gone(Duration::from_secs(2)).await;
                }
            }
        }
        self.stage.flush_log();
    }

    /// Attend la fin de la tache de jeu (verrou libere) au plus `max`. Vrai si elle est terminee.
    async fn wait_game_gone(&self, max: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + max;
        while lock(&self.game).is_some() {
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        true
    }

    /// Change de modpack : ferme le jeu en cours (la confirmation est à la charge de l'interface), attend sa fin,
    /// puis lance `instance_id`. Les vérifications (instance, compte) passent AVANT la fermeture du jeu.
    pub async fn game_switch(self: &Arc<Self>, instance_id: &str) -> Result<(), String> {
        check_id(instance_id)?;
        self.instances.get(instance_id).map_err(|e| user_msg(&e))?;
        if self.auth_status_refresh().await.is_none() {
            return Err("connectez-vous avant de lancer le jeu".into());
        }
        let title = self.instances.get(instance_id).map(|i| i.name).unwrap_or_default();
        self.close_game_for_switch(&title).await?;
        self.launch_with(instance_id, None).await
    }

    /// Rejoint le monde d'un ami depuis n'importe où (p. ex. le panneau en jeu). Enchaîne `join_plan` (échec
    /// rapide : ami hors ligne ou rien d'ouvert, le jeu en cours n'est alors pas touché), `join_start` (sauf si
    /// `instance_id`, une instance invitée déjà créée, est fournie), fermeture du jeu en cours, puis `join_play`.
    /// Le jeu actuel reste ouvert pendant le téléchargement ; la progression passe par `transfer://progress`.
    pub async fn game_join_friend(self: &Arc<Self>, public_key: &str, instance_id: Option<&str>) -> Result<(), String> {
        self.check_friend(public_key)?;
        if let Some(id) = instance_id {
            check_id(id)?;
            self.instances.get(id).map_err(|e| user_msg(&e))?;
        }
        if self.auth_status_refresh().await.is_none() {
            return Err("connectez-vous avant de lancer le jeu".into());
        }
        let plan = self.join_plan(public_key).await?;
        let instance = match instance_id {
            Some(id) => id.to_string(),
            None => {
                // Pas de case de confiance ici : des fichiers inconnus ou non vérifiés font échouer le départ, et
                // l'utilisateur les accepte depuis l'écran « Rejoindre ». Sauf les jars d'un ami « Installer ses mods
                // sans me demander » (`join_plan` les dispense d'accord) ; ses scripts KubeJS font encore échouer le départ.
                self.join_start(public_key, None, &plan.manifest_hash, false).await?;
                let deadline = tokio::time::Instant::now() + JOIN_WAIT_TIMEOUT;
                while lock(&self.join).is_some() {
                    if tokio::time::Instant::now() >= deadline {
                        return Err("le téléchargement du monde de l'ami est trop long".into());
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                lock(&self.last_join_instance).clone().ok_or("la préparation du monde de l'ami a échoué")?
            }
        };
        let title = self.instances.get(&instance).map(|i| i.name).unwrap_or_default();
        self.close_game_for_switch(&title).await?;
        let r = self.join_play(public_key, &instance).await;
        if let Err(e) = &r {
            // `join_play` peut echouer avant meme d'atteindre le lancement (tunnel vers l'ami) : le rideau ferme par le
            // changement de modpack se rouvre sur le launcher, qui affiche l'erreur.
            self.stage.abort_switch(&format!("impossible de rejoindre l'ami : {e}"));
        }
        r
    }
}

impl AppState {
    /// Instance du jeu en cours (en préparation ou lancé), sinon `None`.
    pub fn game_current(&self) -> Option<String> {
        lock(&self.game).clone()
    }

    /// Ferme le jeu en cours sans rien relancer (bouton « Fermer » du panneau en jeu). Dans la zone intégrée, le jeu reçoit
    /// une demande de fermeture et enregistre son monde, jamais forcé ; la fin du jeu ramène le launcher par le rideau.
    /// Hors de la zone : arrêt propre puis forcé après le délai habituel. Rend la main sans attendre la fin du jeu.
    pub async fn game_close(&self) -> Result<(), String> {
        let Some(id) = self.game_current() else { return Ok(()) };
        if self.stage.staged() && lock(&self.game_handle).is_some() {
            if self.kill_loading_game("fermeture depuis le panneau pendant le chargement").await {
                return Ok(());
            }
            self.stage.request_close();
            return Ok(());
        }
        self.instances_kill(&id).await
    }
}

/// Instance du jeu en cours (en préparation ou lancé), `None` sinon.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn game_current(state: State<'_, Arc<AppState>>) -> Option<String> {
    state.game_current()
}

/// Ferme le jeu en cours sans rien relancer (dans la zone intégrée : fermeture propre, le monde est enregistré).
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn game_close(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    state.inner().game_close().await
}

/// Ferme le jeu en cours puis lance l'instance.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn game_switch(state: State<'_, Arc<AppState>>, instance_id: String) -> Result<(), String> {
    state.inner().game_switch(&instance_id).await
}

/// Ferme le jeu si besoin puis rejoint l'ami (plan, transfert, jeu). Échoue s'il y a des fichiers à accepter.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn game_join_friend(
    state: State<'_, Arc<AppState>>,
    public_key: String,
    instance_id: Option<String>,
) -> Result<(), String> {
    state.inner().game_join_friend(&public_key, instance_id.as_deref()).await
}

/// Arrête le jeu de l'instance. Pendant la préparation (état `preparing`), annule le lancement : `launch://state` passe à `exited` sans message.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn instances_kill(state: State<'_, Arc<AppState>>, id: String) -> Result<(), String> {
    state.instances_kill(&id).await
}

/// Supprime l'instance (refusé si elle est en lancement ou en jeu).
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn instances_delete(state: State<'_, Arc<AppState>>, id: String) -> Result<(), String> {
    state.instances_delete(&id)?;
    // Les jars de l'instance restent dans le cache tant qu'une autre instance les utilise : le balayage libère le reste.
    state.inner().store_gc_later(std::time::Duration::from_secs(2), crate::state::STORE_GC_DELETE_MIN_AGE);
    Ok(())
}

/// Modifie les champs donnés d'une instance (les autres restent). `wrapper` : commande d'enrobage placée devant Java, Linux seulement ; chaîne vide = aucune. `java_path` : `""` efface le chemin Java de l'instance, `null` le laisse inchangé ; un Java dont la version ne convient pas à Minecraft fait échouer le lancement (le Java global, lui, est alors ignoré). `jvm_args` et `wrapper` sont découpés façon shell (guillemets simples ou doubles pour une valeur avec espaces) ; un guillemet non fermé est refusé.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn instances_update(
    state: State<'_, Arc<AppState>>,
    id: String,
    name: Option<String>,
    ram_mb: Option<u32>,
    java_path: Option<String>,
    jvm_args: Option<String>,
    wrapper: Option<String>,
) -> Result<Instance, String> {
    state.instances_update(&id, name, ram_mb, java_path, jvm_args, wrapper)
}

/// Ouvre le dossier de l'instance dans le gestionnaire de fichiers.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn instances_open_folder(state: State<'_, Arc<AppState>>, id: String) -> Result<(), String> {
    state.instances_open_folder(&id)
}

/// Fin de `latest.log` (ou `latest.log.old`) de l'instance.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn instances_logs(state: State<'_, Arc<AppState>>, id: String) -> Result<String, String> {
    state.instances_logs(&id)
}

#[cfg(test)]
mod tests;
