//! Cycle d'un lancement dans la Scène : début, suivi, rideau, fermeture, fin de partie.

use std::path::Path;
use std::sync::atomic::Ordering;

use super::core_state::fell_back_exit_line;
use super::health::Ending;
use super::host_api::hide_first_window;
#[cfg(test)]
use super::host_api::HostApi;
use super::Stage;
use crate::state::lock;
#[cfg(test)]
use crate::state::EventSink;

impl Stage {
    /// Un lancement commence dans la Scene : les panneaux se ferment, le chargement s'affiche. L'appelant a verifie
    /// `available()` ; sans hote, sans effet.
    pub fn begin(&self, title: &str, mods_dir: &Path, profile_path: &Path) {
        if let Some(h) = self.host.get() {
            self.refresh_calm(&**h, false);
            self.core.begin_launch();
            h.begin(title, mods_dir, profile_path);
            self.publish();
        }
    }

    pub fn watch(&self, pid: u32) {
        if let Some(h) = self.live_host() {
            h.watch(pid);
            self.publish();
        }
    }

    pub fn feed_line(&self, line: &str) {
        if let Some(h) = self.live_host() {
            h.feed_line(line);
        }
    }

    pub fn is_ready(&self) -> bool {
        self.live_host().is_some_and(|h| h.is_ready())
    }

    pub fn mark_ready(&self, profile_path: &Path) {
        if let Some(h) = self.live_host() {
            h.mark_ready(profile_path);
        }
    }

    /// Le jeu est pret : le rideau s'ouvre sur lui. Refuse des que le launcher se ferme ou que ce jeu est en train d'etre
    /// remplace (changement de modpack) : un jeu qu'on arrete ne doit pas apparaitre.
    pub fn reveal(&self) {
        if let Some(h) = self.live_host() {
            if self.core.no_reveal.load(Ordering::SeqCst) || self.core.switching.load(Ordering::SeqCst) {
                self.note("jeu pret, mais il est en cours d'arret : le rideau reste ferme");
                return;
            }
            self.core.revealed.store(true, Ordering::SeqCst);
            h.reveal();
            self.note("jeu pret : rideau ouvert sur le jeu");
            self.publish();
        }
    }

    /// Le rideau a deja ete ouvert sur le jeu de ce lancement (faux pendant la preparation et le chargement).
    pub fn revealed(&self) -> bool {
        self.core.staged() && self.core.revealed.load(Ordering::SeqCst)
    }

    /// Le launcher se ferme : plus aucun `reveal`.
    pub fn forbid_reveal(&self) {
        self.core.no_reveal.store(true, Ordering::SeqCst);
    }

    /// Inverse de [`Self::forbid_reveal`] : le launcher n'a pas quitté (masqué en fond), un prochain jeu pourra être montré.
    pub fn allow_reveal(&self) {
        self.core.no_reveal.store(false, Ordering::SeqCst);
    }

    /// Attend (brievement) que le journal soit ecrit, avant de quitter le processus.
    pub fn flush_log(&self) {
        if let Some(o) = self.core.outbox.get() {
            o.flush(std::time::Duration::from_secs(1));
        }
    }

    /// Changement de modpack : le rideau se ferme sur le jeu en cours et RESTE ferme apres sa fin, en attendant le `begin` du
    /// jeu suivant. Si ce lancement n'a pas lieu, `abort_switch` doit le rouvrir.
    pub fn begin_close(&self, title: &str) {
        if let Some(h) = self.live_host() {
            self.core.switching.store(true, Ordering::SeqCst);
            h.begin_close(title);
            self.publish();
        }
    }

    pub fn request_close(&self) {
        if let Some(h) = self.live_host() {
            h.request_close();
        }
    }

    /// Le jeu ne s'est pas ferme dans le delai : le rideau se rouvre sur lui (il est toujours la).
    pub fn cancel_close(&self) {
        if let Some(h) = self.live_host() {
            if self.core.switching.swap(false, Ordering::SeqCst) {
                h.cancel_close();
                self.publish();
            }
        }
    }

    /// Le jeu qui devait suivre un changement de modpack ne sera pas lance dans la Scene (lancement refuse, echec avant
    /// `begin`, jeu suivant hors Scene) : le rideau, reste ferme a mi-barre, se rouvre sur le launcher. Sans effet s'il n'y a
    /// pas de changement en attente, ou si l'ancien jeu tourne encore (c'est alors `cancel_close` qui rouvre, sur lui). Vrai si
    /// le rideau a ete rouvert.
    pub fn abort_switch(&self, why: &str) -> bool {
        let Some(h) = self.host.get() else { return false };
        if self.core.staged() || !self.core.switching.swap(false, Ordering::SeqCst) {
            return false;
        }
        // L'hote n'a pas d'ordre « retour au launcher » : on abandonne la fermeture (le rideau n'attend plus de lancement),
        // puis on lui annonce une fin de jeu, qui ramene au launcher avec l'animation habituelle.
        h.cancel_close();
        h.run_finished();
        self.note(&format!("changement de modpack interrompu ({why}) : rideau rouvert sur le launcher"));
        self.publish();
        true
    }

    /// A appeler entre `begin` et `watch`, juste avant de creer le processus du jeu : ce lancement doit-il partir avec sa
    /// premiere fenetre cachee (`switch` : voir `hide_start_switch`) ? L'hote est prevenu dans le meme geste, pour que le
    /// drapeau ne soit jamais transmis au processus sans que quelqu'un se charge d'afficher la fenetre.
    pub fn hide_start(&self, switch: bool) -> bool {
        let Some(h) = self.live_host() else { return false };
        let hide = hide_first_window(switch, true);
        h.expect_hidden(hide);
        if hide {
            self.note("lancement avec fenetre cachee au depart (essai)");
        }
        hide
    }

    /// Le jeu s'est termine de lui-meme avec ce code (consigne a la fin de la tache, voir `run_finished`).
    pub fn game_exited(&self, code: i32) {
        *lock(&self.core.exit_code) = Some(code);
    }

    /// La tache de jeu est terminee (fin du jeu, echec avant ou apres le demarrage, kill). L'hote n'est prevenu que si ce
    /// lancement etait encore dans la Scene : apres un repli il est deja revenu au launcher, et un jeu lance hors Scene ne le
    /// concerne pas. Peut etre appele plusieurs fois pour la meme tache (filet de `GameGuard`) : seul le premier appel compte.
    pub fn run_finished(&self) {
        let code = lock(&self.core.exit_code).take();
        match self.core.end_launch() {
            Ending::Staged => {
                if let Some(h) = self.host.get() {
                    h.run_finished();
                }
                self.note(&match code {
                    Some(c) => format!("fin du jeu (code de sortie {c}) : retour au launcher"),
                    None => "fin de la tache de jeu : retour au launcher".to_string(),
                });
            }
            Ending::FellBack => self.note(&fell_back_exit_line(code)),
            Ending::Outside => {}
        }
        self.publish();
    }

    pub fn set_view(&self, game: bool) {
        if let Some(h) = self.live_host() {
            h.set_view(game);
            self.note(if game { "bascule de vue : jeu" } else { "bascule de vue : launcher" });
            self.publish();
        }
    }

    /// Test : installe un faux hote a la place de la zone de jeu native.
    #[cfg(test)]
    pub(crate) fn install_test_host(&self, host: Box<dyn HostApi>, sink: EventSink) {
        let _ = self.core.sink.set(sink);
        assert!(self.host.set(host).is_ok(), "hote deja installe");
    }
}
