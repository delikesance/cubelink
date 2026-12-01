use super::*;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

const DYNMAP: &str = "# Dynmap\r\ndeftemplatesuffix: v1\r\nwebserver-bindaddress: 0.0.0.0\r\nwebserver-port: 8123\r\nstorage:\r\n  type: filetree\r\n";
const BLUEMAP: &str = "## BlueMap\nenabled: true\nwebroot: \"bluemap/web\"\n\n# The IP-Address that the webserver binds to\n# Use 0.0.0.0 to bind to all\nip: \"0.0.0.0\"\n\nport: 8100\n";
const SQUAREMAP: &str = "config-version: 1\nsettings:\n  internal-webserver:\n    enabled: true\n    bind: 0.0.0.0 # all\n    port: 8080\n  other:\n    bind: 1.2.3.4\n";

#[test]
fn dynmap_key_is_forced_and_crlf_kept() {
    let out = render_hardened("config/dynmap/configuration.txt", DYNMAP).unwrap();
    assert!(out.contains("webserver-bindaddress: 127.0.0.1\r\n"), "{out:?}");
    assert!(out.contains("webserver-port: 8123\r\n") && out.contains("  type: filetree\r\n"));
    assert!(!out.contains("0.0.0.0"));
    // Idempotent.
    assert_eq!(render_hardened("config/dynmap/configuration.txt", &out).unwrap(), out);
}

#[test]
fn dynmap_missing_key_is_appended() {
    let out = render_hardened("config/dynmap/configuration.txt", "webserver-port: 8123").unwrap();
    assert_eq!(out, "webserver-port: 8123\nwebserver-bindaddress: 127.0.0.1\n");
}

#[test]
fn bluemap_ip_is_forced_and_comments_kept() {
    let out = render_hardened("config/bluemap/webserver.conf", BLUEMAP).unwrap();
    assert!(out.contains("\nip: \"127.0.0.1\"\n"), "{out}");
    assert!(out.contains("# Use 0.0.0.0 to bind to all"), "le commentaire reste");
    assert_eq!(out.matches("127.0.0.1").count(), 1);
    assert_eq!(render_hardened("config/bluemap/webserver.conf", &out).unwrap(), out);
}

#[test]
fn bluemap_missing_or_equals_key() {
    let out = render_hardened("config/bluemap/webserver.conf", "enabled: true\n#ip: \"0.0.0.0\"\n").unwrap();
    assert!(out.ends_with("ip: \"127.0.0.1\"\n"), "{out}");
    let out = render_hardened("config/bluemap/webserver.conf", "  ip = \"0.0.0.0\"\nport = 1\n").unwrap();
    assert_eq!(out, "  ip: \"127.0.0.1\"\nport = 1\n");
    // Document entre accolades : laissé tel quel (le contrôle après `Done (` est le filet).
    let braces = "{ ip: \"0.0.0.0\" }\n";
    assert_eq!(render_hardened("config/bluemap/webserver.conf", braces).unwrap(), braces);
    // Une clé qui commence pareil n'est pas `ip`.
    let out = render_hardened("config/bluemap/webserver.conf", "ipv6: true\n").unwrap();
    assert_eq!(out, "ipv6: true\nip: \"127.0.0.1\"\n");
}

#[test]
fn squaremap_nested_bind_only() {
    let out = render_hardened("config/squaremap/config.yml", SQUAREMAP).unwrap();
    assert!(out.contains("    bind: 127.0.0.1\n"), "{out}");
    assert!(out.contains("    bind: 1.2.3.4\n"), "le `bind` d'une autre section reste");
    assert!(out.contains("    port: 8080\n"));
    assert_eq!(render_hardened("config/squaremap/config.yml", &out).unwrap(), out);
    // Section absente : rien n'est créé.
    assert_eq!(render_hardened("config/squaremap/config.yml", "settings:\n  x: 1\n").unwrap(), "settings:\n  x: 1\n");
}

#[test]
fn voicechat_properties_are_forced() {
    let src = "# SVC\nport=24454\nbind_address=\nvoice_host=voice.example.org\nbind_address=0.0.0.0\n";
    let out = render_hardened("config/voicechat/voicechat-server.properties", src).unwrap();
    assert_eq!(out, "# SVC\nport=24454\nbind_address=127.0.0.1\nvoice_host=\n");
}

#[test]
fn unknown_file_is_none() {
    assert!(render_hardened("config/autre.toml", "a=1").is_none());
}

#[tokio::test]
async fn harden_rewrites_existing_files_only() {
    let t = tempfile::tempdir().unwrap();
    let cfg = t.path().join("config/bluemap");
    std::fs::create_dir_all(&cfg).unwrap();
    std::fs::write(cfg.join("webserver.conf"), BLUEMAP).unwrap();
    let done = harden_configs(t.path()).await.unwrap();
    assert_eq!(done, vec!["config/bluemap/webserver.conf".to_string()]);
    assert!(std::fs::read_to_string(cfg.join("webserver.conf")).unwrap().contains("ip: \"127.0.0.1\""));
    // Les mods absents n'ont pas de fichier créé.
    assert!(!t.path().join("config/dynmap").exists());
    assert!(!t.path().join("config/squaremap").exists());
    assert!(!t.path().join("config/voicechat").exists());
    // Deuxième passe : plus rien à faire.
    assert!(harden_configs(t.path()).await.unwrap().is_empty());
}

#[test]
fn voice_chat_detection() {
    assert!(is_voice_chat_id("voicechat") && is_voice_chat_id("Simple-Voice-Chat") && !is_voice_chat_id("lithium"));
    assert!(is_voice_chat_file("voicechat-fabric-1.21.1-2.5.26.jar") && is_voice_chat_file("Simple-Voice-Chat.JAR"));
    assert!(!is_voice_chat_file("lithium.jar") && !is_voice_chat_file("voicechat.txt"));
}

// Échantillons réels de /proc/net (Linux 6.x).
const TCP: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 11111 1 0000000000000000 100 0 0 10 0\n   1: 00000000:1FA4 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 22222 1 0000000000000000 100 0 0 10 0\n   2: 0100007F:1F90 0100007F:9C40 01 00000000:00000000 00:00000000 00000000  1000        0 33333 1 0000000000000000 100 0 0 10 0\n";
const TCP6: &str = "  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 00000000000000000000000001000000:1F90 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 44444 1 0000000000000000 100 0 0 10 0\n   1: 00000000000000000000000000000000:1FA4 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 55555 1 0000000000000000 100 0 0 10 0\n   2: 0000000000000000FFFF00000100007F:1FA5 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 66666 1 0000000000000000 100 0 0 10 0\n";
const UDP: &str = "   sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode ref pointer drops\n  100: 00000000:5EC6 00000000:0000 07 00000000:00000000 00:00000000 00000000  1000        0 77777 2 0000000000000000 0\n  101: 0100007F:0035 0100007F:9999 01 00000000:00000000 00:00000000 00000000  1000        0 88888 2 0000000000000000 0\n";

#[test]
fn proc_net_parsing() {
    let tcp = parse_proc_net(TCP, Proto::Tcp);
    assert_eq!(tcp.len(), 2, "la connexion établie (état 01) n'est pas une écoute");
    assert_eq!((tcp[0].addr, tcp[0].port, tcp[0].inode), (IpAddr::V4(Ipv4Addr::LOCALHOST), 8080, 11111));
    assert_eq!((tcp[1].addr, tcp[1].port), (IpAddr::V4(Ipv4Addr::UNSPECIFIED), 8100));
    let tcp6 = parse_proc_net(TCP6, Proto::Tcp);
    assert_eq!(tcp6.len(), 3);
    assert_eq!(tcp6[0].addr, IpAddr::V6(Ipv6Addr::LOCALHOST));
    assert_eq!(tcp6[1].addr, IpAddr::V6(Ipv6Addr::UNSPECIFIED));
    assert_eq!(tcp6[2].addr, IpAddr::V6("::ffff:127.0.0.1".parse().unwrap()));
    let udp = parse_proc_net(UDP, Proto::Udp);
    assert_eq!(udp.len(), 1);
    assert_eq!((udp[0].addr, udp[0].port), (IpAddr::V4(Ipv4Addr::UNSPECIFIED), 24262));
    assert!(parse_proc_net("", Proto::Tcp).is_empty());
    assert!(parse_proc_net("h\nn'importe quoi\n", Proto::Tcp).is_empty());
}

#[test]
fn loopback_and_exposed() {
    let l = |a: &str, port, proto| Listener { proto, addr: a.parse().unwrap(), port };
    for ok in ["127.0.0.1", "127.5.5.5", "::1", "::ffff:127.0.0.1"] {
        assert!(is_loopback(&ok.parse().unwrap()), "{ok}");
    }
    for bad in ["0.0.0.0", "::", "192.168.1.20", "10.0.0.2", "fe80::1", "::ffff:192.168.1.5"] {
        assert!(!is_loopback(&bad.parse().unwrap()), "{bad}");
    }
    let all = [
        l("127.0.0.1", 25565, Proto::Tcp),
        l("0.0.0.0", 8100, Proto::Tcp),
        l("::", 8100, Proto::Tcp),
        l("192.168.1.20", 24454, Proto::Udp),
        l("::1", 9000, Proto::Tcp),
    ];
    let e = exposed(&all);
    assert_eq!(e.iter().map(|x| (x.proto, x.port)).collect::<Vec<_>>(), vec![(Proto::Tcp, 8100), (Proto::Udp, 24454)]);
}

#[test]
fn windows_tables_parse() {
    let pid = 4242u32;
    let port_be = |p: u16| u32::from(p.to_be());
    let u = |v: u32| v.to_le_bytes();
    // TCP v4 : 2 lignes, une du processus (0.0.0.0:8100), une d'un autre.
    let mut buf = u(2).to_vec();
    for (addr, port, owner) in [([0u8, 0, 0, 0], 8100, pid), ([127, 0, 0, 1], 25565, 1)] {
        buf.extend(u(2)); // état
        buf.extend(addr);
        buf.extend(u(port_be(port)));
        buf.extend(u(0));
        buf.extend(u(0));
        buf.extend(u(owner));
    }
    let got = parse_ip_table(&buf, Proto::Tcp, false, pid);
    assert_eq!(got, vec![Listener { proto: Proto::Tcp, addr: "0.0.0.0".parse().unwrap(), port: 8100 }]);
    // UDP v6 : ::1 puis ::.
    let mut buf = u(2).to_vec();
    let mut lo = [0u8; 16];
    lo[15] = 1;
    for (addr, port) in [(lo, 24454u16), ([0u8; 16], 24455)] {
        buf.extend(addr);
        buf.extend(u(0)); // scope
        buf.extend(u(port_be(port)));
        buf.extend(u(pid));
    }
    let got = parse_ip_table(&buf, Proto::Udp, true, pid);
    assert_eq!(got.len(), 2);
    assert_eq!(exposed(&got), vec![Listener { proto: Proto::Udp, addr: "::".parse().unwrap(), port: 24455 }]);
    // TCP v6.
    let mut buf = u(1).to_vec();
    buf.extend([0u8; 16]);
    buf.extend(u(0));
    buf.extend(u(port_be(8123)));
    buf.extend([0u8; 16]);
    buf.extend(u(0));
    buf.extend(u(0));
    buf.extend(u(2));
    buf.extend(u(pid));
    assert_eq!(parse_ip_table(&buf, Proto::Tcp, true, pid)[0].port, 8123);
    // Tampon tronqué ou vide : pas de panique.
    assert!(parse_ip_table(&buf[..10], Proto::Tcp, true, pid).is_empty());
    assert!(parse_ip_table(&[], Proto::Tcp, false, pid).is_empty());
}

#[test]
fn probable_mod_from_config_log_and_defaults() {
    let t = tempfile::tempdir().unwrap();
    let cfg = t.path().join("config");
    std::fs::create_dir_all(cfg.join("bluemap")).unwrap();
    std::fs::write(cfg.join("bluemap/webserver.conf"), "ip: \"0.0.0.0\"\nport: 9191\n").unwrap();
    std::fs::write(cfg.join("autre.toml"), "max_players = 9191\n").unwrap();
    assert_eq!(probable_mod(9191, t.path(), &[]).as_deref(), Some("BlueMap"), "dossier du mod qui déclare le port");
    // 19191 n'est pas 9191.
    assert_eq!(probable_mod(191, t.path(), &[]), None);
    // Le journal nomme le mod.
    let log = vec!["[12:00:00] [dynmap/INFO]: Web server started on port 7777".to_string()];
    assert_eq!(probable_mod(7777, t.path(), &log).as_deref(), Some("Dynmap"));
    // Port par défaut connu.
    assert_eq!(probable_mod(8123, t.path(), &[]).as_deref(), Some("Dynmap"));
    assert_eq!(probable_mod(31337, t.path(), &[]), None);
}

#[test]
fn message_names_mod_and_port() {
    let l = Listener { proto: Proto::Tcp, addr: "0.0.0.0".parse().unwrap(), port: 8100 };
    assert!(exposure_message(&l, Some("BlueMap"))
        .starts_with("BlueMap écoute sur le port 8100 de ton réseau ; le serveur continue"));
    assert!(exposure_message(&l, None).starts_with("Un mod du serveur écoute sur le port 8100"));
    let u = Listener { proto: Proto::Udp, ..l };
    assert!(exposure_message(&u, None).contains("port UDP 8100"));
}
