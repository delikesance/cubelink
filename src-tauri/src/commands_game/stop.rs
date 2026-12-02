//! Arrêt du jeu en cours : fermeture propre, fermeture du launcher.

use std::time::Duration;

use crate::state::{lock, AppState};

/// Délai maximal pour que le jeu en cours se ferme (kill propre 5 s, puis forcé).
pub const GAME_STOP_TIMEOUT: Duration = Duration::from_secs(30);

/// Fermeture propre d'un jeu dans la zone integree : on laisse le temps d'enregistrer un gros monde, sans jamais forcer.
pub const STAGE_CLOSE_TIMEOUT: Duration = Duration::from_secs(180);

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
    pub(super) async fn wait_game_gone(&self, max: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + max;
        while lock(&self.game).is_some() {
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        true
    }
}
