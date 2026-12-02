//! Fenêtres d'aide créées comme GLFW et SDL.

use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Fenetre d'aide de GLFW, creee comme lui : premier niveau, cachee, 1 x 1 demande.
pub(super) unsafe fn create_glfw_helper(class: &str, register: bool) {
    let hinst = GetModuleHandleW(null());
    let cls = wide(class);
    if register {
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
    }
    let title = wide("GLFW message window");
    CreateWindowExW(
        WS_EX_OVERLAPPEDWINDOW,
        cls.as_ptr(),
        title.as_ptr(),
        WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
        0,
        0,
        1,
        1,
        null_mut(),
        null_mut(),
        hinst,
        null(),
    );
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Fenetre secondaire : defait tout rattachement, ne s'affiche jamais.
unsafe extern "system" fn aux_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_WINDOWPOSCHANGING {
        SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, 0);
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

/// Les fenetres d'aide de SDL 3, creees comme lui : « message seulement », jamais affichees, sans proprietaire possible. Et
/// une fenetre secondaire de premier niveau, cachee, d'une classe de jeu, qui refuse son rattachement.
pub(super) unsafe fn create_helpers() {
    let hinst = GetModuleHandleW(null());
    let helpers: [(&str, u32, i32, HWND, WNDPROC); 3] = [
        ("SDLHelperWindowInputCatcher", WS_OVERLAPPED, CW_USEDEFAULT, HWND_MESSAGE, Some(DefWindowProcW)),
        ("SDL_HIDAPI_DEVICE_DETECTION", 0, 0, HWND_MESSAGE, Some(DefWindowProcW)),
        ("SDL_aux", WS_OVERLAPPEDWINDOW, 300, null_mut(), Some(aux_proc)),
    ];
    for (class, style, pos, parent, wndproc) in helpers {
        let cls = wide(class);
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: wndproc,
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
        CreateWindowExW(0, cls.as_ptr(), cls.as_ptr(), style, pos, pos, pos, pos, parent, null_mut(), hinst, null());
    }
}
