//! Restauration et premier plan.

use super::super::debug::dbg;
use super::super::game_window;
use super::super::util::hw;
use super::super::Shared;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_F11};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// En plein ecran, GLFW REDUIT sa fenetre des qu'elle perd le focus (mesure : 26.2 Fabric, quand le launcher passe en plein
/// ecran ou qu'on ouvre le panneau). Une fenetre du jeu posee et reduite est rouverte, sans l'activer, mais seulement quand le
/// launcher (ou le jeu) est au premier plan : le joueur parti sur une autre application (Alt+Tab) ne doit pas voir revenir par-dessus elle
/// un jeu qui est toujours « au-dessus de tout ». Le focus suit si le panneau n'est pas ouvert.
pub(super) unsafe fn unminimize(s: &Shared, g: HWND) {
    let parent = hw(s.parent);
    if IsIconic(g) == 0 || IsIconic(parent) != 0 {
        return;
    }
    // premier plan : personne (bascule en cours), le launcher ou le jeu ; jamais une autre application
    let fg = GetForegroundWindow();
    let mut fg_pid = 0u32;
    if !fg.is_null() {
        GetWindowThreadProcessId(fg, &mut fg_pid);
    }
    let (closing, panel, ours) = {
        let st = s.lock();
        (
            st.close_asked,
            st.machine.panel_width() > 0,
            fg.is_null() || fg_pid == std::process::id() || st.pids.contains(&fg_pid),
        )
    };
    if closing || !ours {
        return;
    }
    dbg(&format!("fenetre du jeu {:#x} reduite par le jeu : rouverte", g as isize));
    ShowWindowAsync(g, SW_SHOWNOACTIVATE);
    if !panel {
        game_window::foreground(s, g as isize);
    }
}

/// Le launcher qui entre en plein ecran ou en sort (`setFullscreen` de Tauri) PREND l'activation : le joueur qui vient de faire
/// F11 perd le clavier. Une seule fois par bascule, dans les 2 s, quand le launcher est au premier plan (jamais une autre
/// application) et que le panneau est ferme, le focus est rendu au jeu. Appele a chaque `sync` (le launcher qui gagne le focus
/// en declenche un). Jamais touche F11 encore enfoncee : le jeu qui recoit le focus avec F11 appuyee y voit un second F11 et
/// rebascule (mesure sur 26.3 Fabric : entree, puis sortie toute seule 0,7 s apres ; focus rendu 80 ms apres l'appui).
pub(crate) unsafe fn refocus(s: &Shared, g: HWND) {
    const WINDOW: std::time::Duration = std::time::Duration::from_secs(3);
    let fg = GetForegroundWindow();
    let f11_down = GetAsyncKeyState(VK_F11 as i32) as u16 & 0x8000 != 0;
    {
        let mut st = s.lock();
        if !st.refocus {
            return;
        }
        if st.close_asked || st.fullscreen_at.is_none_or(|t| t.elapsed() > WINDOW) {
            st.refocus = false;
            return;
        }
        if fg != hw(s.parent) || st.machine.panel_width() > 0 || f11_down {
            return; // pas encore (bascule en cours, F11 tenue) ou panneau ouvert : on reessaie au prochain sync, dans les 3 s
        }
        st.refocus = false;
    }
    dbg("bascule plein ecran du launcher : focus rendu au jeu");
    game_window::foreground(s, g as isize);
}
