//! Fenêtre du launcher : adoption de l'hôte, calage de la zone de jeu, panneau latéral.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use super::health::StageState;
use super::host_api::HostApi;
use super::layout::{Layout, FALLBACK_PANEL_CSS_PX, FALLBACK_TITLEBAR_CSS_PX};
#[cfg(any(windows, target_os = "linux"))]
use super::platform::own_handle;
use super::Stage;
use crate::state::{lock, EventSink};

impl Stage {
    pub(super) fn has_host(&self) -> bool {
        self.host.get().is_some()
    }

    pub(super) fn publish(&self) {
        if let Some(h) = self.host.get() {
            let (attached, game) = h.view();
            let attached = attached && self.core.staged();
            self.core.set_state(StageState { attached, game: attached && game, panel: attached && h.panel() }, false);
        }
    }

    /// L'hote du lancement en cours, seulement tant que ce lancement est dans la Scene.
    pub(super) fn live_host(&self) -> Option<&dyn HostApi> {
        self.host.get().filter(|_| self.core.staged()).map(|h| &**h)
    }

    /// Transmet a l'hote la preference systeme « afficher les animations » (relue a chaque lancement : pas besoin de
    /// surveiller les changements de reglages de Windows).
    pub(super) fn refresh_calm(&self, h: &dyn HostApi, first: bool) {
        #[cfg(any(windows, target_os = "linux"))]
        let calm = cubelink_host::system::reduced_motion();
        #[cfg(not(any(windows, target_os = "linux")))]
        let calm = false;
        if self.core.calm.swap(calm, Ordering::SeqCst) != calm || first {
            h.set_calm(calm);
            self.note(if calm { "mouvement reduit : rideau sans animation" } else { "animations du rideau actives" });
        }
    }

    /// Cree la zone du jeu dans la fenetre principale. A appeler depuis le fil principal (`setup`). Linux : la zone est une
    /// sous-fenetre X11 de celle du launcher (GDK_BACKEND=x11, voir `lib.rs`) ; sous Wayland natif (pas de XID) ou sans serveur
    /// X11 joignable, le jeu garde sa propre fenetre.
    #[cfg(any(windows, target_os = "linux"))]
    pub fn attach(&self, window: &tauri::WebviewWindow, sink: EventSink) {
        let Some(handle) = own_handle(window) else {
            self.note("Scene indisponible : fenetre du launcher sans identifiant natif (X11 requis sous Linux)");
            return;
        };
        match cubelink_host::GameHost::embed(handle) {
            Ok(h) => {
                let _ = self.core.sink.set(sink);
                let core = self.core.clone();
                h.set_observer(Arc::new(move |ev| match ev {
                    cubelink_host::HostEvent::Log(line) => core.on_log(line),
                    cubelink_host::HostEvent::Adopted { class, after_ms } => core.on_adopted(class, *after_ms),
                    cubelink_host::HostEvent::Fallback { reason, detail } => core.on_fallback(reason.as_str(), detail),
                    cubelink_host::HostEvent::Fullscreen(on) => core.on_fullscreen(*on),
                }));
                self.refresh_calm(&h, true);
                let _ = self.host.set(Box::new(h));
                self.note(match self.unavailable_reason() {
                    None => "Scene activee : le jeu s'affichera dans la fenetre du launcher",
                    Some(_) => "Scene prete mais reglage « Jeu integre » desactive : le jeu gardera sa propre fenetre",
                });
                self.relayout(window);
            }
            Err(e) => {
                tracing::warn!("zone de jeu integree indisponible : {e}");
                self.note(&format!("Scene indisponible : {e}"));
            }
        }
    }

    /// Hors Windows la fenetre d'un autre processus ne s'adopte pas : le jeu garde la sienne.
    #[cfg(not(any(windows, target_os = "linux")))]
    pub fn attach(&self, _window: &tauri::WebviewWindow, _sink: EventSink) {}

    /// Recale la zone du jeu apres un deplacement, un redimensionnement ou un changement de dpi : marges publiees par l'interface
    /// appliquees a la taille actuelle (a defaut : toute la zone sous la barre de titre).
    pub fn relayout(&self, window: &tauri::WebviewWindow) {
        let (Some(h), Ok(size)) = (self.host.get(), window.inner_size()) else { return };
        self.relayout_to(&**h, (size.width as i32, size.height as i32), window.scale_factor().unwrap_or(1.0));
    }

    /// Coeur de [`Stage::relayout`] (testable sans fenetre) : taille client `(largeur, hauteur)` en pixels et facteur d'echelle.
    pub(super) fn relayout_to(&self, h: &dyn HostApi, (cw, ch): (i32, i32), scale: f64) {
        let published = *lock(&self.layout);
        // d'abord l'echelle : le redessin que provoque le recalage doit deja l'utiliser
        h.set_scale(scale as f32);
        let (x, y, w, hgt) = match published {
            Some(l) => l.rect(cw, ch),
            None => {
                let tb = (FALLBACK_TITLEBAR_CSS_PX * scale).round() as i32;
                (0, tb, cw.max(1), (ch - tb).max(1))
            }
        };
        h.relayout(x, y, w, hgt);
    }

    /// L'interface publie la zone de jeu (rectangle de l'element reserve) et la largeur du panneau, en pixels physiques.
    pub fn set_layout(&self, window: &tauri::WebviewWindow, x: i32, y: i32, w: i32, h: i32, panel_w: i32) {
        if !self.has_host() {
            return;
        }
        let Ok(size) = window.inner_size() else { return };
        *lock(&self.layout) = Some(Layout::from_rect(x, y, w, h, panel_w, size.width as i32, size.height as i32));
        self.relayout(window);
    }

    /// Ouvre/ferme le panneau « en jeu ». A l'ouverture, le focus passe au launcher (Echap le ferme) ; refuse hors du jeu.
    pub fn set_panel(&self, window: &tauri::WebviewWindow, open: bool) -> bool {
        let Some(h) = self.live_host() else { return false };
        let published = lock(&self.layout).map(|l| l.panel_w);
        let pw = match published {
            Some(pw) if pw > 0 => pw,
            _ => (FALLBACK_PANEL_CSS_PX * window.scale_factor().unwrap_or(1.0)).round() as i32,
        };
        let changed = h.set_panel(open, pw);
        if changed {
            if open {
                #[cfg(any(windows, target_os = "linux"))]
                if let Some(handle) = own_handle(window) {
                    cubelink_host::foreground::focus_own_window(handle);
                }
                let _ = window.set_focus();
            }
            self.publish();
        }
        changed
    }
}
