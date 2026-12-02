//! Sockets en écoute du processus Java (Linux, Windows) et audit après `Done (`.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Proto {
    Tcp,
    Udp,
}

/// Un socket en écoute (TCP) ou lié (UDP) d'un processus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Listener {
    pub proto: Proto,
    pub addr: IpAddr,
    pub port: u16,
}

/// Adresse de la boucle locale : `127.0.0.0/8`, `::1`, et `::ffff:127.x.x.x`.
pub fn is_loopback(addr: &IpAddr) -> bool {
    match addr {
        IpAddr::V4(a) => a.is_loopback(),
        IpAddr::V6(a) => a.is_loopback() || a.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback()),
    }
}

/// Les écoutes joignables depuis le réseau (tout ce qui n'est pas la boucle locale : `0.0.0.0`, `::`, IP du réseau local).
pub fn exposed(all: &[Listener]) -> Vec<Listener> {
    let mut v: Vec<Listener> = all.iter().filter(|l| !is_loopback(&l.addr)).copied().collect();
    v.sort_by_key(|l| (l.proto == Proto::Udp, l.port));
    v.dedup_by_key(|l| (l.proto, l.port));
    v
}

/// Un socket lu dans `/proc/net/*`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcSocket {
    pub addr: IpAddr,
    pub port: u16,
    pub inode: u64,
}

/// Lit `/proc/net/{tcp,tcp6,udp,udp6}` : les sockets en écoute (TCP état `0A`) ou liés non connectés (UDP état `07`).
/// Une ligne mal formée est ignorée.
pub fn parse_proc_net(text: &str, proto: Proto) -> Vec<ProcSocket> {
    let want = match proto {
        Proto::Tcp => "0A",
        Proto::Udp => "07",
    };
    let mut out = Vec::new();
    for line in text.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 10 || !f[3].eq_ignore_ascii_case(want) {
            continue;
        }
        let Some((a, p)) = f[1].split_once(':') else { continue };
        let (Some(addr), Ok(port), Ok(inode)) = (parse_proc_addr(a), u16::from_str_radix(p, 16), f[9].parse::<u64>())
        else {
            continue;
        };
        if inode != 0 {
            out.push(ProcSocket { addr, port, inode });
        }
    }
    out
}

/// Adresse de `/proc/net/*` : chaque mot de 32 bits est écrit dans l'ordre des octets de la machine (petit-boutiste).
pub(super) fn parse_proc_addr(hex: &str) -> Option<IpAddr> {
    let word = |i: usize| u32::from_str_radix(hex.get(i * 8..i * 8 + 8)?, 16).ok().map(u32::to_le_bytes);
    match hex.len() {
        8 => Some(IpAddr::V4(Ipv4Addr::from(word(0)?))),
        32 => {
            let mut b = [0u8; 16];
            for i in 0..4 {
                b[i * 4..i * 4 + 4].copy_from_slice(&word(i)?);
            }
            Some(IpAddr::V6(Ipv6Addr::from(b)))
        }
        _ => None,
    }
}

/// Lit une table de `GetExtendedTcpTable` (`TCP_TABLE_OWNER_PID_LISTENER`) ou de `GetExtendedUdpTable`
/// (`UDP_TABLE_OWNER_PID`) et rend les sockets du processus `pid`. Le tampon est un compte de lignes (`u32`) suivi des
/// lignes ; tout est en `u32` petit-boutiste, le port est dans les 16 bits bas, en ordre réseau.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn parse_ip_table(buf: &[u8], proto: Proto, v6: bool, pid: u32) -> Vec<Listener> {
    // (taille de la ligne, décalage de l'adresse, du port, du PID) ; la ligne TCP v4 commence par l'état.
    let (row, addr_off, port_off, pid_off) = match (proto, v6) {
        (Proto::Tcp, false) => (24, 4, 8, 20),
        (Proto::Tcp, true) => (56, 0, 20, 52),
        (Proto::Udp, false) => (12, 0, 4, 8),
        (Proto::Udp, true) => (28, 0, 20, 24),
    };
    let u32_at = |b: &[u8], o: usize| b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]));
    let Some(n) = u32_at(buf, 0) else { return Vec::new() };
    let mut out = Vec::new();
    for i in 0..n as usize {
        let Some(r) = buf.get(4 + i * row..4 + (i + 1) * row) else { break };
        let (Some(port), Some(owner)) = (u32_at(r, port_off), u32_at(r, pid_off)) else { break };
        if owner != pid {
            continue;
        }
        let addr = if v6 {
            let mut a = [0u8; 16];
            a.copy_from_slice(&r[addr_off..addr_off + 16]);
            IpAddr::V6(Ipv6Addr::from(a))
        } else {
            IpAddr::V4(Ipv4Addr::new(r[addr_off], r[addr_off + 1], r[addr_off + 2], r[addr_off + 3]))
        };
        out.push(Listener { proto, addr, port: u16::from_be((port & 0xFFFF) as u16) });
    }
    out
}

/// Les sockets en écoute ou liés du processus `pid` (seulement lui, pas ses enfants : le serveur est le Java lancé
/// directement).
#[cfg(target_os = "linux")]
pub fn listeners_of(pid: u32) -> std::io::Result<Vec<Listener>> {
    let mut inodes: HashSet<u64> = HashSet::new();
    for e in std::fs::read_dir(format!("/proc/{pid}/fd"))? {
        let Ok(target) = std::fs::read_link(e?.path()) else { continue };
        if let Some(n) = target.to_string_lossy().strip_prefix("socket:[").and_then(|s| s.strip_suffix(']')) {
            if let Ok(n) = n.parse() {
                inodes.insert(n);
            }
        }
    }
    let mut out = Vec::new();
    for (file, proto) in [("tcp", Proto::Tcp), ("tcp6", Proto::Tcp), ("udp", Proto::Udp), ("udp6", Proto::Udp)] {
        // La table du processus (son espace de noms réseau), pas celle de l'appelant.
        let Ok(text) = std::fs::read_to_string(format!("/proc/{pid}/net/{file}")) else { continue };
        for s in parse_proc_net(&text, proto) {
            if inodes.contains(&s.inode) {
                out.push(Listener { proto, addr: s.addr, port: s.port });
            }
        }
    }
    Ok(out)
}

#[cfg(windows)]
pub fn listeners_of(pid: u32) -> std::io::Result<Vec<Listener>> {
    let mut out = Vec::new();
    for (proto, v6) in [(Proto::Tcp, false), (Proto::Tcp, true), (Proto::Udp, false), (Proto::Udp, true)] {
        let buf = win_table(proto, v6)?;
        out.extend(parse_ip_table(&buf, proto, v6, pid));
    }
    Ok(out)
}

/// Table des sockets de tout le système, par `GetExtendedTcpTable` / `GetExtendedUdpTable`.
#[cfg(windows)]
pub(super) fn win_table(proto: Proto, v6: bool) -> std::io::Result<Vec<u8>> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, GetExtendedUdpTable, TCP_TABLE_OWNER_PID_LISTENER, UDP_TABLE_OWNER_PID,
    };
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    let family = u32::from(if v6 { AF_INET6 } else { AF_INET });
    let mut buf: Vec<u8> = vec![0; 4096];
    // La table peut grandir entre deux appels : quelques essais.
    for _ in 0..8 {
        let mut size = buf.len() as u32;
        let ptr = buf.as_mut_ptr().cast::<core::ffi::c_void>();
        // SAFETY : `ptr` désigne `size` octets écrivables, `buf` vit pendant l'appel ; l'API n'écrit pas au-delà de `size`.
        let rc = unsafe {
            match proto {
                Proto::Tcp => GetExtendedTcpTable(ptr, &mut size, 0, family, TCP_TABLE_OWNER_PID_LISTENER, 0),
                Proto::Udp => GetExtendedUdpTable(ptr, &mut size, 0, family, UDP_TABLE_OWNER_PID, 0),
            }
        };
        match rc {
            0 => {
                buf.truncate((size as usize).min(buf.len()));
                return Ok(buf);
            }
            ERROR_INSUFFICIENT_BUFFER => buf.resize(size as usize + 4096, 0),
            e => return Err(std::io::Error::from_raw_os_error(e as i32)),
        }
    }
    Err(std::io::Error::other("table des sockets instable"))
}

/// Plateformes sans lecture des sockets : aucun contrôle possible.
#[cfg(not(any(target_os = "linux", windows)))]
pub fn listeners_of(_pid: u32) -> std::io::Result<Vec<Listener>> {
    Ok(Vec::new())
}

/// Délai entre les deux lectures qui confirment une écoute UDP.
pub(super) const UDP_CONFIRM: Duration = Duration::from_millis(600);

/// Les écoutes non loopback du processus `pid`. Une écoute UDP n'est retenue que si elle est encore là à une
/// seconde lecture (les sockets UDP éphémères de Java ne sont pas des écoutes). Si la lecture est impossible, rien
/// n'est signalé (un contrôle impossible n'est pas une exposition) et la cause est journalisée.
pub async fn audit(pid: u32) -> Vec<Listener> {
    let read = move || tokio::task::spawn_blocking(move || listeners_of(pid));
    let first = match read().await {
        Ok(Ok(v)) => exposed(&v),
        Ok(Err(e)) => {
            tracing::warn!("contrôle des sockets du serveur impossible : {e}");
            return Vec::new();
        }
        Err(_) => return Vec::new(),
    };
    if !first.iter().any(|l| l.proto == Proto::Udp) {
        return first;
    }
    tokio::time::sleep(UDP_CONFIRM).await;
    let second: HashSet<(Proto, u16)> = match read().await {
        Ok(Ok(v)) => exposed(&v).iter().map(|l| (l.proto, l.port)).collect(),
        _ => HashSet::new(),
    };
    first.into_iter().filter(|l| l.proto == Proto::Tcp || second.contains(&(l.proto, l.port))).collect()
}

// ---------------------------------------------------------------------------------------------------------------
// Mod probable, message
// ---------------------------------------------------------------------------------------------------------------
