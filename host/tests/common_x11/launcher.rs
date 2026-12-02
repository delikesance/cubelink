//! Fenêtre « launcher » du test.

use super::reads::visible;
use super::x;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::wrapper::ConnectionExt as _;

/// Fenetre de premier niveau du test, dans le role de celle du launcher. Detruite a la fin du test, meme en cas d'echec.
pub struct Parent {
    pub xid: u32,
}

impl Parent {
    pub fn new() -> Parent {
        let (c, root) = x();
        let xid = c.generate_id().unwrap();
        let aux = CreateWindowAux::new().background_pixel(c.setup().roots[0].white_pixel);
        c.create_window(0, xid, *root, 120, 80, 960, 640, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
        let cls = b"cubelink-test-parent\0CubelinkTestParent\0";
        c.change_property8(PropMode::REPLACE, xid, AtomEnum::WM_CLASS, AtomEnum::STRING, cls).unwrap();
        c.map_window(xid).unwrap();
        c.flush().unwrap();
        wait_until("fenetre parente affichee", Duration::from_secs(5), || visible(xid));
        Parent { xid }
    }

    pub fn id(&self) -> isize {
        self.xid as isize
    }

    pub fn client_size(&self) -> (i32, i32) {
        let g = x().0.get_geometry(self.xid).unwrap().reply().unwrap();
        (g.width as i32, g.height as i32)
    }

    /// Rectangle ecran d'une zone `(x, y, largeur, hauteur)` donnee en coordonnees client.
    pub fn to_screen(&self, zone: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
        let t = x().0.translate_coordinates(self.xid, x().1, zone.0 as i16, zone.1 as i16).unwrap().reply().unwrap();
        (t.dst_x as i32, t.dst_y as i32, zone.2, zone.3)
    }
}

impl Drop for Parent {
    fn drop(&mut self) {
        let _ = x().0.destroy_window(self.xid);
        let _ = x().0.flush();
    }
}

pub fn pump_for(d: Duration) {
    std::thread::sleep(d);
}

/// Attend que `cond` soit vraie ; echec du test (avec `what`) si elle ne l'est pas dans `timeout`.
#[track_caller]
pub fn wait_until(what: &str, timeout: Duration, mut cond: impl FnMut() -> bool) {
    let end = Instant::now() + timeout;
    loop {
        if cond() {
            return;
        }
        assert!(Instant::now() < end, "delai depasse ({} s) : {what}", timeout.as_secs());
        std::thread::sleep(Duration::from_millis(2));
    }
}
