//! Faux jeu Win32 lancé par le test.

use super::launcher::wait_until;
use super::reads::{title, windows_of, GLFW_HELPER_TITLE};
use super::CREATE_NO_WINDOW;
use std::ffi::c_void;
use std::ptr::null;
use std::time::Duration;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    TerminateProcess, WaitForSingleObject, PROCESS_INFORMATION, STARTF_USESHOWWINDOW, STARTUPINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Un faux jeu en cours d'execution. TUE par son pid a la fin du test, meme en cas d'echec (`Drop` pendant le deroulement du panic).
pub struct FakeGame {
    process: isize,
    pid: u32,
}

// `CreateProcessW` declare ici : la bibliotheque standard ne sait pas (hors nightly) passer `wShowWindow`, et la declaration de
// `windows-sys` demanderait une fonctionnalite de plus pour un seul appel de test.
#[link(name = "kernel32")]
extern "system" {
    fn CreateProcessW(
        app: *const u16,
        cmd: *mut u16,
        pa: *const c_void,
        ta: *const c_void,
        inherit: i32,
        flags: u32,
        env: *const c_void,
        dir: *const u16,
        si: *const STARTUPINFOW,
        pi: *mut PROCESS_INFORMATION,
    ) -> i32;
}

impl FakeGame {
    /// Arguments : voir `src/bin/fake-game.rs`.
    pub fn spawn(args: &[&str]) -> FakeGame {
        Self::start(args, false)
    }

    /// Comme `spawn`, lance CACHE : `STARTUPINFO` avec `STARTF_USESHOWWINDOW` et `SW_HIDE`, comme le launcher en lancement cache.
    pub fn spawn_hidden(args: &[&str]) -> FakeGame {
        Self::start(args, true)
    }

    fn start(args: &[&str], hidden: bool) -> FakeGame {
        // arguments du faux jeu : des mots simples, sans espace ni guillemet
        let line = format!("\"{}\" {}", env!("CARGO_BIN_EXE_fake-game"), args.join(" "));
        let mut line: Vec<u16> = line.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let mut si: STARTUPINFOW = std::mem::zeroed();
            si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
            if hidden {
                si.dwFlags = STARTF_USESHOWWINDOW;
                si.wShowWindow = SW_HIDE as u16;
            }
            let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
            let ok = CreateProcessW(
                null(),
                line.as_mut_ptr(),
                null(),
                null(),
                0,
                CREATE_NO_WINDOW,
                null(),
                null(),
                &si,
                &mut pi,
            );
            assert!(ok != 0, "lancement du faux jeu");
            CloseHandle(pi.hThread);
            FakeGame { process: pi.hProcess as isize, pid: pi.dwProcessId }
        }
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Le processus s'est arrete.
    pub fn exited(&mut self) -> bool {
        unsafe { WaitForSingleObject(self.process as HANDLE, 0) == WAIT_OBJECT_0 }
    }

    /// La fenetre de premier niveau de classe `class` du faux jeu, si elle existe.
    /// (La fenetre d'aide de GLFW 3.3, de meme classe que la fenetre du jeu, n'en est pas une.)
    pub fn window(&self, class: &str) -> Option<isize> {
        windows_of(self.pid(), class).into_iter().find(|h| title(*h) != GLFW_HELPER_TITLE)
    }
}

impl Drop for FakeGame {
    fn drop(&mut self) {
        unsafe {
            TerminateProcess(self.process as HANDLE, 1);
            WaitForSingleObject(self.process as HANDLE, 5000);
            CloseHandle(self.process as HANDLE);
        }
    }
}

/// Demande au faux jeu d'occuper de lui-meme tout l'ecran avec sa fenetre `win` (message applicatif `WM_APP + 1`, pas une entree),
/// et attend qu'il l'ait fait : c'est le jeu qui deplace sa fenetre, comme un passage en plein ecran.
#[track_caller]
pub fn game_grabs_screen(win: isize) {
    ask_game(win, WM_APP + 1);
}

/// Demande au faux jeu de remettre lui-meme son cadre a `win` et de l'agrandir autour de sa zone cliente (`WM_APP + 2`), comme
/// GLFW quand le jeu change ses attributs de fenetre ; attend qu'il l'ait fait.
#[track_caller]
pub fn game_reframes(win: isize) {
    ask_game(win, WM_APP + 2);
}

#[track_caller]
fn ask_game(win: isize, msg: u32) {
    let before = unsafe { GetWindowLongPtrW(win as HWND, GWLP_USERDATA) };
    assert!(unsafe { PostMessageW(win as HWND, msg, 0, 0) } != 0, "message au faux jeu");
    wait_until(
        "le faux jeu a obei",
        Duration::from_secs(5),
        || unsafe { GetWindowLongPtrW(win as HWND, GWLP_USERDATA) } > before,
    );
}
