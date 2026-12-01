//! Création de la zone du jeu et fenêtre de scène.

use super::super::curtain_window::TIMER_CURTAIN;
use super::super::util::{hw, register_class, wide};
use super::super::{on_reveal, shared, Shared, WM_APP_CURTAIN_ON, WM_APP_REVEAL};
use super::curtain::{curtain_on, curtain_proc};
use std::ptr::{null, null_mut};
use std::sync::atomic::Ordering;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Cree la zone du jeu (fenetre fille de la fenetre du launcher : cible des messages de l'API) et le rideau. Sur le fil du launcher.
pub(crate) unsafe fn create(s: &Shared) -> Result<(), String> {
    let parent = hw(s.parent);
    let hinst = GetModuleHandleW(null());
    register_class("CubelinkStage", Some(stage_proc), GetStockObject(BLACK_BRUSH) as isize);
    register_class("CubelinkCurtain", Some(curtain_proc), 0);
    let scls = wide("CubelinkStage");
    let stage = CreateWindowExW(
        0,
        scls.as_ptr(),
        null(),
        WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
        0,
        0,
        10,
        10,
        parent,
        null_mut(),
        hinst,
        null(),
    );
    if stage.is_null() {
        return Err("CreateWindowExW (zone du jeu) a echoue".into());
    }
    s.host.store(stage as isize, Ordering::SeqCst);
    let ccls = wide("CubelinkCurtain");
    // Fenetre « possedee » par celle du launcher (toujours au-dessus d'elle, absente de la barre des taches), traversee par la souris.
    let curtain = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
        ccls.as_ptr(),
        null(),
        WS_POPUP,
        0,
        0,
        10,
        10,
        parent,
        null_mut(),
        hinst,
        null(),
    );
    if curtain.is_null() {
        return Err("CreateWindowExW (rideau) a echoue".into());
    }
    s.curtain.store(curtain as isize, Ordering::SeqCst);
    SetTimer(curtain, TIMER_CURTAIN, 16, None);
    Ok(())
}

unsafe extern "system" fn stage_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(s) = shared() else { return DefWindowProcW(hwnd, msg, wp, lp) };
    match msg {
        WM_SIZE => {
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            super::super::util::paint_background(hwnd);
            0
        }
        WM_SETFOCUS => 0,
        WM_APP_CURTAIN_ON => {
            curtain_on(s);
            0
        }
        WM_APP_REVEAL => {
            on_reveal(s, hwnd, wp != 0);
            0
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
