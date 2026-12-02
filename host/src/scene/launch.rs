//! Lancement et suivi du jeu.

use super::backend::Backend;
use super::common::Common;
use super::GameHost;
use crate::flow::{Bar, Content, Event, CAPTION_SWITCH};
use crate::progress::{count_jars, feed_tracker, line_body, Profile, Tracker};
use std::path::Path;
use std::time::Duration;

impl<B: Backend> GameHost<B> {
    /// Cree la zone du jeu dans `parent` (HWND de la fenetre du launcher sous Windows, XID sous X11) et le rideau, et demarre les
    /// fils de l'hote. Windows : a appeler DEPUIS LE FIL qui possede `parent` (sa boucle de messages anime le rideau). X11 : `Err`
    /// si aucun serveur X11 n'est joignable (`DISPLAY`), le jeu garde alors sa propre fenetre. Un seul hote par processus.
    pub fn embed(parent: isize) -> Result<Self, String> {
        Ok(Self { s: B::install(parent)? })
    }

    /// Place la zone du jeu et le rideau (coordonnees physiques dans la zone cliente de la fenetre parente).
    pub fn relayout(&self, x: i32, y: i32, w: i32, h: i32) {
        self.s.lock().view = (x, y, w.max(1), h.max(1));
        self.s.sync();
    }

    /// Un lancement commence : les panneaux se ferment sur le launcher (ou sur le jeu en cours) puis le chargement s'affiche.
    /// Le lancement est (de nouveau) dans la Scene : `staged` redevient vrai.
    pub fn begin(&self, title: &str, caption: &str, mods_dir: Option<&Path>, profile_path: Option<&Path>) {
        // lectures disque hors du verrou
        let n = mods_dir.map_or(0, count_jars);
        let prev = profile_path.and_then(Profile::load);
        let todo = {
            let mut st = self.s.lock();
            let todo = B::dispatch(&mut st, Event::BeginLaunch);
            st.fell_back = false;
            st.expect_hidden = false; // consigne du lancement precedent : a redonner pour celui-ci
            st.tracker = Some(Tracker::new(n, prev));
            st.title = title.to_string();
            // la fermeture de l'ancien jeu vient d'occuper la 1re moitie de la barre
            let second_half = st.machine.content() == Content::Launch(Bar::SecondHalf);
            st.caption = if second_half { CAPTION_SWITCH } else { caption }.to_string();
            todo
        };
        self.s.log(format!("lancement : rideau ferme ({n} mods)"));
        self.s.run(&todo);
    }

    /// Surveille les fenetres du processus `pid` (le nouveau jeu) : elles seront adoptees des leur creation.
    pub fn watch(&self, pid: u32) {
        let todo = {
            let mut st = self.s.lock();
            let todo = B::dispatch(&mut st, Event::Watch);
            B::reset_for_watch(&mut st);
            st.reset_for_watch(pid);
            todo
        };
        self.s.run(&todo);
        self.s.log(format!("surveillance des fenetres du processus {pid}"));
        self.s.start_watch(pid);
    }

    /// Une ligne de la sortie du jeu (alimente l'avancement du lancement ou de la fermeture). Le bruit repete (voir `is_noise`) n'est
    /// pas compte comme de l'activite : un jeu qui se plaint en boucle est « silencieux » pour la quietude du `is_ready`.
    pub fn feed_line(&self, line: &str) {
        let mut guard = self.s.lock();
        let st: &mut Common<B::Win> = &mut guard;
        if let Some(t) = st.tracker.as_mut() {
            if feed_tracker(t, &mut st.last_body, line) {
                st.noise_lines += 1;
            }
        } else {
            st.last_body = Some(line_body(line).to_string());
        }
        if let Some(c) = st.closer.as_mut() {
            c.feed_line(line);
        }
    }

    /// Le jeu a l'air pret (textures assemblees, fenetre affichee, plus de bruit utile depuis `quiet`) ou la fenetre est affichee
    /// depuis trop longtemps (`max`) : on ne laisse jamais le rideau bloque, meme si le jeu continue d'ecrire (l'ouverture forcee est
    /// journalisee avec sa raison). Apres un repli il n'y a plus rien a attendre de la Scene : vrai aussi (le rideau est deja
    /// rouvert, `mark_ready` et `reveal` sont alors sans effet). Si aucune fenetre n'apparait, c'est le delai de garde
    /// (`crate::guard::NO_WINDOW_GUARD`) qui declenche le repli.
    pub fn is_ready(&self, quiet: Duration, max: Duration) -> bool {
        let forced = {
            let mut st = self.s.lock();
            if st.fell_back || st.tracker.as_ref().is_some_and(|t| t.looks_ready(quiet)) {
                return true;
            }
            let Some(elapsed) = st.shown_at.map(|t| t.elapsed()).filter(|e| *e > max) else { return false };
            let first = !std::mem::replace(&mut st.forced_logged, true);
            let (phase, silent) =
                st.tracker.as_ref().map_or((None, Duration::ZERO), |t| (Some(t.phase()), t.silent_for()));
            first.then(|| format!("ouverture forcee du rideau : fenetre du jeu affichee depuis {} s (maximum {} s), etape {:?}, derniere ligne utile il y a {:.1} s, {} ligne(s) repetee(s) ecartee(s)", elapsed.as_secs(), max.as_secs(), phase, silent.as_secs_f32(), st.noise_lines))
        };
        if let Some(m) = forced {
            self.s.log(m);
        }
        true
    }

    /// Le jeu est pret : la barre atteint 100 %, l'historique des durees est enregistre.
    pub fn mark_ready(&self, profile_path: Option<&Path>) {
        let profile = {
            let mut st = self.s.lock();
            st.tracker.as_mut().map(|t| {
                t.mark_ready();
                t.finish_profile()
            })
        };
        // ecriture du fichier hors du verrou
        if let (Some(profile), Some(path)) = (profile, profile_path) {
            profile.save(path);
        }
    }
}
