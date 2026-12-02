//! Lectures Win32 : titre, styles, propriétaire, rectangle, visibilité.

use super::wide;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    CreateRectRgn, DeleteObject, GetRgnBox, GetWindowRgn, MonitorFromWindow, MONITOR_DEFAULTTONULL,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Le rideau de l'hote de CE processus (un vrai launcher, ou un autre test, peut avoir le sien sur le meme bureau).
pub fn curtain() -> isize {
    *windows_of(std::process::id(), "CubelinkCurtain").first().expect("fenetre du rideau introuvable")
}

pub const GLFW_HELPER_TITLE: &str = "GLFW message window";

/// Titre d'une fenetre, lu sans envoyer de message a son processus.
pub fn title(h: isize) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { InternalGetWindowText(h as HWND, buf.as_mut_ptr(), 128) };
    String::from_utf16_lossy(&buf[..n.clamp(0, 128) as usize])
}

/// Etat du bureau autour de la fenetre parente `parent`, pour le message d'un echec : une fenetre possedee (rideau, jeu adopte)
/// disparait avec sa proprietaire si celle-ci est reduite ou cachee par autre chose que le test.
pub fn desktop_state(parent: isize) -> String {
    let fg = unsafe { GetForegroundWindow() } as isize;
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(fg as HWND, &mut pid) };
    format!(
        "fenetre parente : visible {}, reduite {} ; premier plan : {} (processus {pid}, le test est {})",
        visible(parent),
        unsafe { IsIconic(parent as HWND) } != 0,
        class_of(fg),
        std::process::id()
    )
}

/// `a` est au-dessus de `b` dans l'ordre Z.
pub fn above(a: isize, b: isize) -> bool {
    let mut w = b as HWND;
    loop {
        w = unsafe { GetWindow(w, GW_HWNDPREV) };
        if w.is_null() {
            return false;
        }
        if w as isize == a {
            return true;
        }
    }
}

/// Fenetres de premier niveau de classe `class` du processus `pid`.
pub fn windows_of(pid: u32, class: &str) -> Vec<isize> {
    struct Ctx<'a> {
        pid: u32,
        class: &'a str,
        out: Vec<isize>,
    }
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> i32 {
        let ctx = &mut *(lp as *mut Ctx);
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, &mut pid);
        if pid == ctx.pid && class_of(h as isize) == ctx.class {
            ctx.out.push(h as isize);
        }
        1
    }
    let mut ctx = Ctx { pid, class, out: Vec::new() };
    unsafe { EnumWindows(Some(cb), &mut ctx as *mut Ctx as LPARAM) };
    ctx.out
}

/// Fenetres de premier niveau VISIBLES du processus `pid`, toutes classes : ce que le joueur (et la barre des taches) peut voir.
pub fn visible_windows_of(pid: u32) -> Vec<isize> {
    struct Ctx {
        pid: u32,
        out: Vec<isize>,
    }
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> i32 {
        let ctx = &mut *(lp as *mut Ctx);
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, &mut pid);
        if pid == ctx.pid && IsWindowVisible(h) != 0 {
            ctx.out.push(h as isize);
        }
        1
    }
    let mut ctx = Ctx { pid, out: Vec::new() };
    unsafe { EnumWindows(Some(cb), &mut ctx as *mut Ctx as LPARAM) };
    ctx.out
}

/// Fenetres « message seulement » (parent `HWND_MESSAGE`) de classe `class` du processus `pid`. `EnumWindows` ne les voit pas.
pub fn message_windows_of(pid: u32, class: &str) -> Vec<isize> {
    let cls = wide(class);
    let (mut out, mut prev) = (Vec::new(), null_mut());
    loop {
        prev = unsafe { FindWindowExW(HWND_MESSAGE, prev, cls.as_ptr(), null()) };
        if prev.is_null() {
            return out;
        }
        let mut owner_pid = 0u32;
        unsafe { GetWindowThreadProcessId(prev, &mut owner_pid) };
        if owner_pid == pid {
            out.push(prev as isize);
        }
    }
}

pub fn class_of(h: isize) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(h as HWND, buf.as_mut_ptr(), 128) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Rectangle ecran (x, y, largeur, hauteur).
pub fn rect(h: isize) -> (i32, i32, i32, i32) {
    unsafe {
        let mut r: RECT = std::mem::zeroed();
        GetWindowRect(h as HWND, &mut r);
        (r.left, r.top, r.right - r.left, r.bottom - r.top)
    }
}

pub fn style(h: isize) -> u32 {
    unsafe { GetWindowLongPtrW(h as HWND, GWL_STYLE) as u32 }
}

pub fn exstyle(h: isize) -> u32 {
    unsafe { GetWindowLongPtrW(h as HWND, GWL_EXSTYLE) as u32 }
}

pub fn owner(h: isize) -> isize {
    unsafe { GetWindow(h as HWND, GW_OWNER) as isize }
}

pub fn visible(h: isize) -> bool {
    unsafe { IsWindowVisible(h as HWND) != 0 }
}

pub fn exists(h: isize) -> bool {
    unsafe { IsWindow(h as HWND) != 0 }
}

/// La fenetre a un cadre complet (barre de titre).
pub fn framed(h: isize) -> bool {
    style(h) & WS_CAPTION == WS_CAPTION
}

/// La fenetre touche un ecran (une fenetre garee en (-32000, -32000) n'en touche aucun).
pub fn on_screen(h: isize) -> bool {
    unsafe { !MonitorFromWindow(h as HWND, MONITOR_DEFAULTTONULL).is_null() }
}

/// La bande du panneau « en jeu » est decoupee : la region de la fenetre est plus etroite qu'elle. (Une fenetre posee porte
/// toujours une region, pleine sans panneau.)
pub fn panel_cut(h: isize) -> bool {
    unsafe {
        let probe = CreateRectRgn(0, 0, 0, 0);
        let kind = GetWindowRgn(h as HWND, probe);
        let mut b: RECT = std::mem::zeroed();
        GetRgnBox(probe, &mut b);
        DeleteObject(probe as _);
        let (_, _, w, _) = rect(h);
        kind != 0 && b.right - b.left < w
    }
}

/// La fenetre porte une region, quelle qu'elle soit.
pub fn has_region(h: isize) -> bool {
    unsafe {
        let probe = CreateRectRgn(0, 0, 0, 0);
        let kind = GetWindowRgn(h as HWND, probe);
        DeleteObject(probe as _);
        kind != 0 // 0 = ERROR : aucune region
    }
}

/// La fenetre est telle qu'un joueur la retrouve apres un repli : visible, a l'ecran, avec son cadre, sans proprietaire, sans
/// decoupe, avec un bouton dans la barre des taches (ni fenetre-outil ni possedee).
#[track_caller]
pub fn assert_given_back(h: isize) {
    assert!(exists(h), "la fenetre rendue n'existe plus");
    assert!(visible(h), "fenetre rendue invisible");
    assert!(on_screen(h), "fenetre rendue hors ecran : {:?}", rect(h));
    assert!(framed(h), "fenetre rendue sans cadre : style {:#x}", style(h));
    assert_eq!(owner(h), 0, "fenetre rendue encore possedee");
    assert!(!has_region(h), "fenetre rendue encore decoupee");
    assert_eq!(exstyle(h) & WS_EX_TOOLWINDOW, 0, "fenetre rendue absente de la barre des taches");
}
