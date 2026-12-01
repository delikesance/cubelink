//! Faux jeu X11 lancé par le test.

use super::launcher::wait_until;
use super::reads::windows_of;
use super::{atom, x};
use std::process::{Child, Command};
use std::time::Duration;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;

/// Un faux jeu en cours d'execution. TUE a la fin du test, meme en cas d'echec.
pub struct FakeGame {
    child: Child,
}

impl FakeGame {
    /// Arguments : voir `src/bin/fake-game.rs`.
    pub fn spawn(args: &[&str]) -> FakeGame {
        let child = Command::new(env!("CARGO_BIN_EXE_fake-game")).args(args).spawn().expect("lancement du faux jeu");
        FakeGame { child }
    }

    /// Tue le faux jeu (fin brutale, sa fenetre disparait).
    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Le processus s'est arrete.
    pub fn exited(&mut self) -> bool {
        self.child.try_wait().ok().flatten().is_some()
    }

    /// La fenetre de classe `class` du faux jeu, si elle existe.
    pub fn window(&self, class: &str) -> Option<u32> {
        windows_of(self.pid(), class).into_iter().next()
    }
}

impl Drop for FakeGame {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn ask_game(win: u32, name: &str) {
    let (c, _) = x();
    let acks = atom("_FAKE_GAME_ACKS");
    let count = |w: u32| {
        c.get_property(false, w, acks, AtomEnum::CARDINAL, 0, 1)
            .ok()
            .and_then(|k| k.reply().ok())
            .and_then(|r| r.value32().and_then(|mut v| v.next()))
            .unwrap_or(0)
    };
    let before = count(win);
    let ev = ClientMessageEvent::new(32, win, atom(name), [0u32; 5]);
    c.send_event(false, win, EventMask::NO_EVENT, ev).unwrap();
    c.flush().unwrap();
    wait_until("le faux jeu a obei", Duration::from_secs(5), || count(win) > before);
}

/// Demande au faux jeu d'occuper de lui-meme tout l'ecran avec sa fenetre (message client, pas une entree) ; attend qu'il l'ait fait.
#[track_caller]
pub fn game_grabs_screen(win: u32) {
    ask_game(win, "_FAKE_GAME_GRAB");
}

/// Le faux jeu quitte son plein ecran de lui-meme.
#[track_caller]
pub fn game_leaves_screen(win: u32) {
    ask_game(win, "_FAKE_GAME_UNGRAB");
}

/// Le faux jeu demande le plein ecran comme GLFW : message client `_NET_WM_STATE` a la racine. `action` : 0 retire, 1 ajoute, 2 bascule.
#[track_caller]
pub fn game_sends_net_wm_state(win: u32, action: u32) {
    ask_game(win, ["_FAKE_GAME_EWMH_REMOVE", "_FAKE_GAME_EWMH_ADD", "_FAKE_GAME_EWMH_TOGGLE"][action as usize]);
}

/// Atomes de `_NET_WM_STATE` d'une fenetre (vide : propriete absente).
pub fn net_wm_state(win: u32) -> Vec<u32> {
    let r = x().0.get_property(false, win, atom("_NET_WM_STATE"), AtomEnum::ATOM, 0, 64).unwrap().reply().unwrap();
    r.value32().map(|v| v.collect()).unwrap_or_default()
}

pub fn fullscreen_atom() -> u32 {
    atom("_NET_WM_STATE_FULLSCREEN")
}
