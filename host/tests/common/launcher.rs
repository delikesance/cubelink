//! Fenêtre « launcher » du test.

use super::wide;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Fenetre de premier niveau du test, dans le role de celle du launcher. Detruite a la fin du test, meme en cas d'echec.
pub struct Parent {
    pub hwnd: isize,
}

impl Parent {
    /// A appeler sur le fil du test : c'est sa boucle de messages (`pump`) qui anime le rideau.
    pub fn new() -> Parent {
        unsafe {
            // comme le launcher : coordonnees en pixels physiques (sinon Windows les arrondit et les relectures different d'un pixel)
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let hinst = GetModuleHandleW(null());
            let cls = wide("CubelinkTestParent");
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(DefWindowProcW),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: null_mut(),
                hCursor: null_mut(),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: cls.as_ptr(),
            };
            RegisterClassW(&wc);
            let title = wide("Test de la Scene Cubelink");
            let hwnd = CreateWindowExW(
                0,
                cls.as_ptr(),
                title.as_ptr(),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                120,
                80,
                960,
                640,
                null_mut(),
                null_mut(),
                hinst,
                null(),
            );
            assert!(!hwnd.is_null(), "CreateWindowExW a echoue : ces tests ont besoin d'une session de bureau");
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            Parent { hwnd: hwnd as isize }
        }
    }

    /// Identifiant natif a passer a `GameHost::embed` (meme nom que sous X11).
    pub fn id(&self) -> isize {
        self.hwnd
    }

    pub fn client_size(&self) -> (i32, i32) {
        unsafe {
            let mut r: RECT = std::mem::zeroed();
            GetClientRect(self.hwnd as HWND, &mut r);
            (r.right, r.bottom)
        }
    }

    /// Rectangle ecran d'une zone `(x, y, largeur, hauteur)` donnee en coordonnees client.
    pub fn to_screen(&self, zone: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
        unsafe {
            let mut pt = POINT { x: zone.0, y: zone.1 };
            ClientToScreen(self.hwnd as HWND, &mut pt);
            (pt.x, pt.y, zone.2, zone.3)
        }
    }
}

impl Drop for Parent {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.hwnd as HWND) };
    }
}

/// Traite les messages en attente du fil du test (minuteur et messages du rideau, zone de jeu).
pub fn pump() {
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Pompe les messages pendant `d`.
pub fn pump_for(d: Duration) {
    let end = Instant::now() + d;
    while Instant::now() < end {
        pump();
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Pompe les messages jusqu'a ce que `cond` soit vraie ; echec du test (avec `what`) si elle ne l'est pas dans `timeout`.
#[track_caller]
pub fn wait_until(what: &str, timeout: Duration, mut cond: impl FnMut() -> bool) {
    let end = Instant::now() + timeout;
    loop {
        pump();
        if cond() {
            return;
        }
        assert!(Instant::now() < end, "delai depasse ({} s) : {what}", timeout.as_secs());
        std::thread::sleep(Duration::from_millis(2));
    }
}
