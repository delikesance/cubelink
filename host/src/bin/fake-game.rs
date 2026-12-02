//! Faux jeu des tests d'integration de la Scene (`host/tests`) : ce que l'hote voit d'un vrai jeu, sans Java ni carte graphique.
//!
//!   `fake-game <classe> <delai_ms> [disown] [helpers]`
//!                                             : cree (cachee) une fenetre de premier niveau de la classe demandee (`GLFW30`,
//!                                               `SDL_app`, `LWJGL`), l'affiche apres `delai_ms`, pompe ses messages, se ferme
//!                                               proprement sur `WM_CLOSE`. `disown` : defait tout rattachement (le proprietaire
//!                                               est retire a chaque changement de position ou de cadre), pour le repli
//!                                               « adoption refusee ». `helpers` : comme SDL 3, cree APRES l'affichage de la
//!                                               fenetre principale deux fenetres d'aide « message seulement » (parent
//!                                               `HWND_MESSAGE`), `SDLHelperWindowInputCatcher` et `SDL_HIDAPI_DEVICE_DETECTION`,
//!                                               plus une vraie fenetre secondaire cachee (`SDL_aux`) qui refuse tout proprietaire.
//!                                               Sur le message `WM_APP + 1` (poste par le test), la fenetre principale
//!                                               occupe d'elle-meme tout l'ecran, comme un jeu qui passe en plein ecran, et
//!                                               compte la demande dans `GWLP_USERDATA`.
//!                                               `glfwhelper` : comme GLFW, cree AVANT la fenetre principale ses fenetres
//!                                               d'aide cachees, de premier niveau : `GLFW3 Helper` (GLFW 3.4) et, si la classe
//!                                               demandee est `GLFW30`, une `GLFW30` titree `GLFW message window` (GLFW 3.3).
//!                                               `stall=<ms>` : comme un jeu qui charge ses mods, ne pompe aucun message entre la creation
//!                                               de sa fenetre et `ms` apres l'avoir AFFICHEE (au premier plan de l'ordre Z).
//!                                               `reframe=<ms>` : `ms` apres la creation, remet son cadre a sa fenetre et
//!                                               l'agrandit autour de sa zone cliente, comme GLFW (`updateWindowStyles`) ; idem
//!                                               sur le message `WM_APP + 2`. `late=<ms>` : ne cree sa fenetre qu'apres `ms`.
//!                                               Premier affichage : comme GLFW 3.4, la commande de `STARTUPINFO`
//!                                               (`STARTF_USESHOWWINDOW`) remplace `SW_SHOWNA` : lance avec `SW_HIDE`, le faux
//!                                               jeu n'affiche donc JAMAIS sa fenetre lui-meme. `nostartup` : ignore la consigne
//!                                               (GLFW 3.3, SDL, LWJGL 2).
//!   `fake-game none`                          : aucune fenetre, le processus vit (repli « aucune fenetre »).
//!
//! Dans tous les cas le processus s'arrete seul au bout de deux minutes : un test interrompu ne laisse rien trainer.
//!
//! Variante LINUX (X11, `x11rb`, pour `tests/x11_*.rs` et `tests/scene_*.rs`) : meme contrat d'arguments, sans Win32. Fenetre 870 x 520 en (200, 150),
//! `WM_CLASS` = la classe demandee, `_NET_WM_PID`, `WM_DELETE_WINDOW` (le processus s'arrete dessus). Options reprises : `disown`
//! (quand son parent n'est plus la racine, se reparente sur la racine), `glfwhelper` (cree AVANT sa fenetre deux fenetres d'aide
//! minuscules, jamais affichees : `GLFW3 Helper` et `SDLHelperWindowInputCatcher`), `stall=<ms>`, `late=<ms>`, `grab=x,y,l,h`
//! (le rectangle pris par GRAB : un moniteur parmi plusieurs). Message client
//! `_FAKE_GAME_GRAB` : la fenetre prend d'elle-meme la taille de l'ecran (plein ecran), `_FAKE_GAME_UNGRAB` : elle reprend sa
//! taille ; chacun incremente la propriete `_FAKE_GAME_ACKS` de la fenetre (le test sait que le jeu a obei). Pas de gestionnaire de
//! fenetres : rien n'y est emule (cadre, barre des taches).
//! `syncwait` (Linux) : comme SDL 3 (`SDL_SyncWindow`), toutes les 700 ms apres l'affichage il demande un deplacement ET un
//! redimensionnement de sa fenetre puis ATTEND un `ConfigureNotify` SYNTHETIQUE (ICCCM 4.1.5 : `send_event`, coordonnees absolues en
//! racine ; `syncmax=<n>` : s'arrete apres `n` demandes) ; sans reponse en 2 s c'est un echec (SDL : « Failed to synchronize SDL window »). Compteurs : proprietes
//! `_FAKE_GAME_SYNC_OK` / `_FAKE_GAME_SYNC_FAIL` de la fenetre ; `_FAKE_GAME_CN` = dernier `ConfigureNotify` synthetique recu
//! `[x, y, largeur, hauteur, nombre]`, qu'il ait ete demande ou non (le launcher deplace sans que le jeu ait rien demande).

/// Duree de vie maximale.
#[cfg(windows)]
const LIFETIME_MS: u32 = 120_000;

#[cfg(windows)]
#[path = "fake-game/imp.rs"]
mod imp;
#[cfg(target_os = "linux")]
#[path = "fake-game/imp_x11.rs"]
mod imp_x11;

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("none") => std::thread::sleep(std::time::Duration::from_millis(LIFETIME_MS as u64)),
        Some(class) => {
            let show_ms = args.get(1).and_then(|a| a.parse().ok()).unwrap_or(300);
            imp::options(&args);
            imp::run(class, show_ms, args.iter().any(|a| a == "disown"), args.iter().any(|a| a == "helpers"));
        }
        None => {
            eprintln!("usage : fake-game <classe> <delai_ms> [disown] [helpers] [glfwhelper] [stall=<ms>] [reframe=<ms>] [late=<ms>] [nostartup] | fake-game none");
            std::process::exit(2);
        }
    }
}

#[cfg(target_os = "linux")]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("none") => std::thread::sleep(std::time::Duration::from_secs(120)),
        Some(_) => imp_x11::run(&args),
        None => {
            eprintln!(
                "usage : fake-game <classe> <delai_ms> [disown] [glfwhelper] [stall=<ms>] [late=<ms>] | fake-game none"
            );
            std::process::exit(2);
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn main() {
    eprintln!("fake-game : faux jeu des tests de la Scene, sans objet sur cette plateforme");
}
