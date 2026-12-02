//! Faux jeu Windows (Win32) : fenetre, minuteurs, fenetres d'aide.

use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{ClientToScreen, GetStockObject, DKGRAY_BRUSH};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{GetStartupInfoW, STARTF_USESHOWWINDOW, STARTUPINFOW};
use windows_sys::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::LIFETIME_MS;

#[path = "imp/helpers.rs"]
mod helpers;

use helpers::{create_glfw_helper, create_helpers};

const TIMER_SHOW: usize = 1;
const TIMER_LIFETIME: usize = 2;
const TIMER_HELPERS: usize = 3;
/// « Passe en plein ecran » (voir l'en-tete).
const WM_APP_GRAB: u32 = WM_APP + 1;
/// Delai entre l'affichage de la fenetre principale et la creation des fenetres d'aide.
const HELPERS_AFTER_MS: u32 = 200;

static DISOWN: AtomicBool = AtomicBool::new(false);
static HELPERS: AtomicBool = AtomicBool::new(false);
static GLFW_HELPER: AtomicBool = AtomicBool::new(false);
static STALL_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

static NO_STARTUP: AtomicBool = AtomicBool::new(false);
static REFRAME_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static LATE_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
const TIMER_REFRAME: usize = 4;
/// « Remets ton cadre » (voir l'en-tete).
const WM_APP_REFRAME: u32 = WM_APP + 2;

/// Commande du premier affichage : celle du lanceur (`STARTUPINFO`) si elle est donnee, comme GLFW 3.4.
unsafe fn show_cmd() -> i32 {
    let mut si: STARTUPINFOW = std::mem::zeroed();
    si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    GetStartupInfoW(&mut si);
    if !NO_STARTUP.load(Ordering::Relaxed) && si.dwFlags & STARTF_USESHOWWINDOW != 0 {
        si.wShowWindow as i32
    } else {
        SW_SHOWNA
    }
}

/// Comme `updateWindowStyles` de GLFW : cadre complet, rectangle agrandi autour de la zone cliente.
unsafe fn reframe(hwnd: HWND) {
    let mut rc: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut rc);
    let style = (GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & !WS_POPUP) | WS_OVERLAPPEDWINDOW;
    let mut tl = POINT { x: rc.left, y: rc.top };
    ClientToScreen(hwnd, &mut tl);
    let mut full = RECT { left: tl.x, top: tl.y, right: tl.x + rc.right, bottom: tl.y + rc.bottom };
    AdjustWindowRectEx(&mut full, style, 0, GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32);
    SetWindowLongPtrW(hwnd, GWL_STYLE, style as isize);
    SetWindowPos(
        hwnd,
        null_mut(),
        full.left,
        full.top,
        full.right - full.left,
        full.bottom - full.top,
        SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOACTIVATE,
    );
}

/// Options par mot-cle (`glfwhelper`, `stall=<ms>`, `reframe=<ms>`, `late=<ms>`, `nostartup`).
pub fn options(args: &[String]) {
    let num = |key: &str| args.iter().find_map(|a| a.strip_prefix(key)).and_then(|v| v.parse().ok()).unwrap_or(0);
    NO_STARTUP.store(args.iter().any(|a| a == "nostartup"), Ordering::Relaxed);
    REFRAME_MS.store(num("reframe="), Ordering::Relaxed);
    LATE_MS.store(num("late="), Ordering::Relaxed);
    GLFW_HELPER.store(args.iter().any(|a| a == "glfwhelper"), Ordering::Relaxed);
    let stall = args.iter().find_map(|a| a.strip_prefix("stall=")).and_then(|v| v.parse().ok()).unwrap_or(0);
    STALL_MS.store(stall, Ordering::Relaxed);
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER if wp == TIMER_SHOW => {
            KillTimer(hwnd, TIMER_SHOW);
            ShowWindow(hwnd, show_cmd());
            if HELPERS.load(Ordering::Relaxed) {
                SetTimer(hwnd, TIMER_HELPERS, HELPERS_AFTER_MS, None);
            }
            0
        }
        WM_TIMER if wp == TIMER_HELPERS => {
            KillTimer(hwnd, TIMER_HELPERS);
            create_helpers();
            0
        }
        WM_TIMER if wp == TIMER_LIFETIME => {
            DestroyWindow(hwnd);
            0
        }
        WM_WINDOWPOSCHANGING if DISOWN.load(Ordering::Relaxed) => {
            SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, 0);
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_TIMER if wp == TIMER_REFRAME => {
            KillTimer(hwnd, TIMER_REFRAME);
            reframe(hwnd);
            0
        }
        WM_APP_REFRAME => {
            reframe(hwnd);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, GetWindowLongPtrW(hwnd, GWLP_USERDATA) + 1);
            0
        }
        WM_APP_GRAB => {
            SetWindowPos(
                hwnd,
                null_mut(),
                0,
                0,
                GetSystemMetrics(SM_CXSCREEN),
                GetSystemMetrics(SM_CYSCREEN),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, GetWindowLongPtrW(hwnd, GWLP_USERDATA) + 1);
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

pub fn run(class: &str, show_ms: u32, disown: bool, helpers: bool) {
    DISOWN.store(disown, Ordering::Relaxed);
    HELPERS.store(helpers, Ordering::Relaxed);
    unsafe {
        // comme Java : tailles et positions en pixels physiques
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hinst = GetModuleHandleW(null());
        let cls: Vec<u16> = class.encode_utf16().chain(std::iter::once(0)).collect();
        let title: Vec<u16> = "Faux jeu Cubelink".encode_utf16().chain(std::iter::once(0)).collect();
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: null_mut(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: GetStockObject(DKGRAY_BRUSH) as _,
            lpszMenuName: null(),
            lpszClassName: cls.as_ptr(),
        };
        RegisterClassW(&wc);
        if GLFW_HELPER.load(Ordering::Relaxed) {
            create_glfw_helper("GLFW3 Helper", true);
            if class == "GLFW30" {
                create_glfw_helper("GLFW30", false);
            }
        }
        let late = LATE_MS.load(Ordering::Relaxed);
        if late > 0 {
            std::thread::sleep(std::time::Duration::from_millis(late as u64));
        }
        // creee CACHEE puis affichee plus tard, comme un jeu qui prepare son contexte graphique avant de se montrer
        let hwnd = CreateWindowExW(
            0,
            cls.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW,
            200,
            150,
            870,
            520,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        );
        if hwnd.is_null() {
            eprintln!("fake-game : CreateWindowExW a echoue");
            std::process::exit(2);
        }
        let stall = STALL_MS.load(Ordering::Relaxed);
        if stall > 0 {
            // Aucun message traite entre la creation et l'affichage, ni apres : la fenetre est affichee par le jeu, passe devant
            // tout APRES coup (comme `glfwFocusWindow`), puis le fil se tait.
            let nap = |ms: u32| std::thread::sleep(std::time::Duration::from_millis(ms as u64));
            nap(show_ms);
            ShowWindow(hwnd, show_cmd());
            nap(300);
            // Un processus d'arriere-plan (ce faux jeu, sous `cargo test`) n'obtient pas le haut de la pile par
            // `BringWindowToTop` ; l'aller-retour par « toujours au-dessus » l'y met vraiment, comme un jeu au premier plan.
            let keep = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, keep);
            SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, keep);
            nap(stall);
        } else {
            SetTimer(hwnd, TIMER_SHOW, show_ms.max(1), None);
            let reframe_ms = REFRAME_MS.load(Ordering::Relaxed);
            if reframe_ms > 0 {
                SetTimer(hwnd, TIMER_REFRAME, reframe_ms, None);
            }
        }
        SetTimer(hwnd, TIMER_LIFETIME, LIFETIME_MS, None);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
