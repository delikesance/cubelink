//! Faux jeu Linux (X11, `x11rb`).

use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

const LIFETIME: Duration = Duration::from_secs(120);

fn atom(c: &RustConnection, name: &str) -> u32 {
    c.intern_atom(false, name.as_bytes()).expect("intern_atom").reply().expect("atome").atom
}

/// Cree une fenetre de premier niveau (cachee) de la classe `class`.
fn create(c: &RustConnection, root: u32, class: &str, rect: (i16, i16, u16, u16)) -> u32 {
    let win = c.generate_id().expect("id");
    let screen = &c.setup().roots[0];
    let aux = CreateWindowAux::new().background_pixel(screen.white_pixel).event_mask(EventMask::STRUCTURE_NOTIFY);
    c.create_window(0, win, root, rect.0, rect.1, rect.2, rect.3, 0, WindowClass::INPUT_OUTPUT, 0, &aux)
        .expect("create_window");
    let cls = format!("{class}\0{class}\0");
    c.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, cls.as_bytes()).unwrap();
    c.change_property8(PropMode::REPLACE, win, AtomEnum::WM_NAME, AtomEnum::STRING, class.as_bytes()).unwrap();
    c.change_property32(PropMode::REPLACE, win, atom(c, "_NET_WM_PID"), AtomEnum::CARDINAL, &[std::process::id()])
        .unwrap();
    c.change_property32(
        PropMode::REPLACE,
        win,
        atom(c, "WM_PROTOCOLS"),
        AtomEnum::ATOM,
        &[atom(c, "WM_DELETE_WINDOW")],
    )
    .unwrap();
    win
}

/// Options de la ligne de commande (voir l'en-tete de `fake-game.rs`).
struct Options<'a> {
    class: &'a str,
    show_ms: u64,
    disown: bool,
    helpers: bool,
    stall: u64,
    late: u64,
    syncwait: bool,
    syncmax: u32,
    /// `grab=x,y,l,h` : rectangle pris au message GRAB (un moniteur parmi plusieurs) ; par defaut, toute la racine
    grab_rect: Option<(i32, i32, u32, u32)>,
}

impl<'a> Options<'a> {
    fn parse(args: &'a [String]) -> Options<'a> {
        let class = args[0].as_str();
        let show_ms: u64 = args.get(1).and_then(|a| a.parse().ok()).unwrap_or(300);
        let opt =
            |k: &str| args.iter().find_map(|a| a.strip_prefix(k)).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        let (disown, helpers) = (args.iter().any(|a| a == "disown"), args.iter().any(|a| a == "glfwhelper"));
        let (stall, late) = (opt("stall="), opt("late="));
        let syncwait = args.iter().any(|a| a == "syncwait");
        let grab_rect: Option<(i32, i32, u32, u32)> = args.iter().find_map(|a| a.strip_prefix("grab=")).and_then(|v| {
            let v: Vec<i32> = v.split(',').filter_map(|n| n.parse().ok()).collect();
            if let [x, y, w, h] = v[..] {
                Some((x, y, w.max(1) as u32, h.max(1) as u32))
            } else {
                None
            }
        });
        Options { class, show_ms, disown, helpers, stall, late, syncwait, syncmax: opt("syncmax=") as u32, grab_rect }
    }
}

/// Atomes internes une fois pour toutes.
struct Names {
    sync_ok: u32,
    sync_fail: u32,
    cn: u32,
    grab: u32,
    ungrab: u32,
    acks: u32,
    delete: u32,
    /// comme GLFW / SDL : `_NET_WM_STATE` (data[0] : 0 retire, 1 ajoute, 2 bascule ; data[1] : plein ecran) envoye a la RACINE
    ewmh: [u32; 3],
    net_state: u32,
    net_fs: u32,
}

impl Names {
    fn intern(c: &RustConnection) -> Names {
        Names {
            sync_ok: atom(c, "_FAKE_GAME_SYNC_OK"),
            sync_fail: atom(c, "_FAKE_GAME_SYNC_FAIL"),
            cn: atom(c, "_FAKE_GAME_CN"),
            grab: atom(c, "_FAKE_GAME_GRAB"),
            ungrab: atom(c, "_FAKE_GAME_UNGRAB"),
            acks: atom(c, "_FAKE_GAME_ACKS"),
            delete: atom(c, "WM_DELETE_WINDOW"),
            ewmh: [
                atom(c, "_FAKE_GAME_EWMH_REMOVE"),
                atom(c, "_FAKE_GAME_EWMH_ADD"),
                atom(c, "_FAKE_GAME_EWMH_TOGGLE"),
            ],
            net_state: atom(c, "_NET_WM_STATE"),
            net_fs: atom(c, "_NET_WM_STATE_FULLSCREEN"),
        }
    }
}

/// Le faux jeu : sa connexion, sa fenetre et les compteurs qu'il publie en proprietes.
struct Fake<'a> {
    c: RustConnection,
    root: u32,
    o: Options<'a>,
    names: Names,
    screen_size: (u16, u16),
    t0: Instant,
    win: Option<u32>,
    mapped: bool,
    helper_made: bool,
    sync_ok: u32,
    sync_fail: u32,
    cn_count: u32,
    n_acks: u32,
    pending: Option<Instant>,
    idle_since: Instant,
    asked: u32,
    toggle: bool,
}

impl<'a> Fake<'a> {
    fn connect(args: &'a [String]) -> Fake<'a> {
        let o = Options::parse(args);
        let (c, n) = RustConnection::connect(None).expect("connexion X11 (DISPLAY)");
        let root = c.setup().roots[n].root;
        let names = Names::intern(&c);
        let screen_size = (c.setup().roots[n].width_in_pixels, c.setup().roots[n].height_in_pixels);
        Fake {
            c,
            root,
            o,
            names,
            screen_size,
            t0: Instant::now(),
            win: None,
            mapped: false,
            helper_made: false,
            sync_ok: 0,
            sync_fail: 0,
            cn_count: 0,
            n_acks: 0,
            pending: None,
            idle_since: Instant::now(),
            asked: 0,
            toggle: false,
        }
    }

    /// Cree les fenetres d'aide, la fenetre principale (apres `late`) et l'affiche (apres `late + show_ms`).
    fn create_and_map(&mut self) {
        if self.o.helpers && !self.helper_made {
            create(&self.c, self.root, "GLFW3 Helper", (0, 0, 1, 1));
            create(&self.c, self.root, "SDLHelperWindowInputCatcher", (0, 0, 10, 10));
            self.helper_made = true;
        }
        if self.win.is_none() && self.t0.elapsed() >= Duration::from_millis(self.o.late) {
            self.win = Some(create(&self.c, self.root, self.o.class, (200, 150, 870, 520)));
            self.c.flush().unwrap();
        }
        if let Some(w) = self.win {
            if !self.mapped && self.t0.elapsed() >= Duration::from_millis(self.o.late + self.o.show_ms) {
                self.c.map_window(w).unwrap();
                self.c.flush().unwrap();
                self.mapped = true;
                if self.o.stall > 0 {
                    std::thread::sleep(Duration::from_millis(self.o.stall)); // ne pompe plus rien : comme un jeu qui charge ses mods
                }
            }
        }
    }

    /// `syncwait` : demande un deplacement ET un redimensionnement, puis compte la reponse (ou son absence).
    fn drive_sync(&mut self) {
        if let (true, Some(w), true) = (self.o.syncwait, self.win, self.mapped) {
            if self.pending.is_none()
                && (self.o.syncmax == 0 || self.asked < self.o.syncmax)
                && self.idle_since.elapsed() >= Duration::from_millis(700)
            {
                self.toggle = !self.toggle;
                self.asked += 1;
                let (x, y, cw, ch) = if self.toggle { (10, 12, 800, 500) } else { (14, 8, 810, 490) };
                self.c.configure_window(w, &ConfigureWindowAux::new().x(x).y(y).width(cw).height(ch)).unwrap();
                self.c.flush().unwrap();
                self.pending = Some(Instant::now());
            } else if self.pending.is_some_and(|t| t.elapsed() > Duration::from_secs(2)) {
                self.sync_fail += 1;
                self.c
                    .change_property32(
                        PropMode::REPLACE,
                        w,
                        self.names.sync_fail,
                        AtomEnum::CARDINAL,
                        &[self.sync_fail],
                    )
                    .unwrap();
                self.c.flush().unwrap();
                self.pending = None;
                self.idle_since = Instant::now();
            }
        }
    }

    /// Traite les evenements en attente ; vrai quand le jeu doit s'arreter (`WM_DELETE_WINDOW`).
    fn pump(&mut self) -> bool {
        while let Ok(Some(ev)) = self.c.poll_for_event() {
            match ev {
                Event::ConfigureNotify(e)
                    if self.o.syncwait && Some(e.window) == self.win && e.response_type & 0x80 != 0 =>
                {
                    self.on_synthetic_configure(&e);
                }
                Event::ClientMessage(m) if m.type_ == self.names.grab || m.type_ == self.names.ungrab => {
                    self.on_grab(m.type_ == self.names.grab);
                }
                Event::ClientMessage(m) if self.names.ewmh.contains(&m.type_) => self.on_ewmh(m.type_),
                Event::ClientMessage(m) if m.format == 32 && m.data.as_data32()[0] == self.names.delete => return true,
                Event::ReparentNotify(e) if self.o.disown && Some(e.window) == self.win && e.parent != self.root => {
                    self.c.reparent_window(e.window, self.root, 200, 150).unwrap();
                    self.c.flush().unwrap();
                }
                _ => {}
            }
        }
        false
    }

    /// `ConfigureNotify` synthetique (ICCCM 4.1.5) : compte, et solde la demande en attente.
    fn on_synthetic_configure(&mut self, e: &ConfigureNotifyEvent) {
        self.cn_count += 1;
        self.c
            .change_property32(
                PropMode::REPLACE,
                e.window,
                self.names.cn,
                AtomEnum::CARDINAL,
                &[e.x as i32 as u32, e.y as i32 as u32, e.width as u32, e.height as u32, self.cn_count],
            )
            .unwrap();
        if self.pending.take().is_some() {
            self.sync_ok += 1;
            self.c
                .change_property32(PropMode::REPLACE, e.window, self.names.sync_ok, AtomEnum::CARDINAL, &[self.sync_ok])
                .unwrap();
            self.idle_since = Instant::now();
        }
        self.c.flush().unwrap();
    }

    /// `_FAKE_GAME_GRAB` / `_FAKE_GAME_UNGRAB` : prend la taille de l'ecran (ou du rectangle `grab=`), ou la rend.
    fn on_grab(&mut self, grab: bool) {
        let Some(w) = self.win else { return };
        let rect: (i32, i32, u32, u32) = if grab {
            self.o.grab_rect.unwrap_or((0, 0, self.screen_size.0 as u32, self.screen_size.1 as u32))
        } else {
            (200, 150, 870, 520)
        };
        let aux = ConfigureWindowAux::new().x(rect.0).y(rect.1).width(rect.2).height(rect.3);
        self.c.configure_window(w, &aux).unwrap();
        self.ack(w);
    }

    /// Message d'etat EWMH envoye a la racine, comme GLFW / SDL.
    fn on_ewmh(&mut self, kind: u32) {
        let Some(w) = self.win else { return };
        let action = self.names.ewmh.iter().position(|a| *a == kind).unwrap_or(0) as u32;
        let msg = ClientMessageEvent::new(32, w, self.names.net_state, [action, self.names.net_fs, 0, 1, 0]);
        self.c
            .send_event(false, self.root, EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT, msg)
            .unwrap();
        self.ack(w);
    }

    /// Le test sait que le jeu a obei : un accuse de plus dans `_FAKE_GAME_ACKS`.
    fn ack(&mut self, w: u32) {
        self.n_acks += 1;
        self.c.change_property32(PropMode::REPLACE, w, self.names.acks, AtomEnum::CARDINAL, &[self.n_acks]).unwrap();
        self.c.flush().unwrap();
    }
}

pub fn run(args: &[String]) {
    let mut g = Fake::connect(args);
    loop {
        if g.t0.elapsed() > LIFETIME {
            return;
        }
        g.create_and_map();
        g.drive_sync();
        if g.pump() {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}
