//! Endpoint iroh sans relais (#55) et classes d'adresses.
//!
//! - [`build_endpoint_with`] : crée l'endpoint **sans relais**. Le code ami ne porte aucune adresse : un pair se
//!   retrouve par sa clé, via la DHT Mainline en production ([`Lookup::Dht`]) ou un dossier partagé en test
//!   ([`Lookup::Dir`]), et par les adresses mémorisées des amis.
//! - [`classify`] : classe une adresse IP (publique, réseau local, lien local…), pour ne publier que les adresses
//!   joignables depuis Internet.
//!
//! Les relais d'une adresse mémorisée sont ignorés : on ne contacte jamais un relais que l'utilisateur n'a pas choisi.

use std::net::IpAddr;

use core_lib::types::{Error, Result};
use iroh::endpoint::presets;
use iroh::{Endpoint, RelayMode, SecretKey};

/// Où l'endpoint publie ses adresses et cherche celles des pairs (le code ami n'en porte jamais).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    /// Aucune découverte : seules les adresses mémorisées servent.
    None,
    /// DHT Mainline (production).
    Dht,
    /// Dossier partagé entre applications de la même machine (tests seulement, voir [`crate::dir_lookup`]).
    Dir(std::path::PathBuf),
}

async fn bind(secret: SecretKey, alpns: Vec<Vec<u8>>, ports: Option<(u16, bool)>, lookup: Lookup) -> Result<Endpoint> {
    let me = secret.public();
    let mut b = Endpoint::builder(presets::Minimal).secret_key(secret).relay_mode(RelayMode::Disabled).alpns(alpns);
    match lookup {
        Lookup::None => {}
        Lookup::Dht => b = b.address_lookup(crate::dht::address_lookup()),
        Lookup::Dir(dir) => b = b.address_lookup(crate::dir_lookup::DirLookup::new(dir, me)),
    }
    if let Some((port, v6)) = ports {
        let bad = |e: &dyn std::fmt::Display| Error::Network(format!("adresse de liaison : {e}"));
        b = b.bind_addr(format!("0.0.0.0:{port}")).map_err(|e| bad(&e))?;
        if v6 {
            // Port voisin : sur certains systèmes `[::]:p` entre en conflit avec `0.0.0.0:p` (double pile).
            b = b.bind_addr(format!("[::]:{}", port.wrapping_add(1))).map_err(|e| bad(&e))?;
        }
    }
    b.bind().await.map_err(|e| Error::Network(format!("création de l'endpoint : {e}")))
}

/// Crée l'endpoint iroh : aucun relais, aucune découverte d'adresses (voir l'en-tête du module). `secret` est la clé
/// secrète de l'identité. `port` : port UDP fixe voulu (IPv4 ; IPv6 sur le port suivant), pour que les adresses mémorisées par les amis
/// ne se périment pas à chaque démarrage ; occupé ou refusé (pas d'IPv6 : IPv4 seul d'abord), on se replie sur un port
/// libre. `None` ou `0` : port libre.
pub async fn build_endpoint(secret: SecretKey, alpns: Vec<Vec<u8>>, port: Option<u16>) -> Result<Endpoint> {
    build_endpoint_with(secret, alpns, port, Lookup::None).await
}

/// Comme [`build_endpoint`], avec la DHT Mainline si `dht` : nos adresses y sont publiées et celles d'un pair connu
/// par sa seule clé y sont cherchées (voir [`crate::dht`]). Toujours aucun relais.
pub async fn build_endpoint_with(
    secret: SecretKey,
    alpns: Vec<Vec<u8>>,
    port: Option<u16>,
    lookup: Lookup,
) -> Result<Endpoint> {
    if let Some(p) = port.filter(|p| *p != 0) {
        // IPv6 seulement si le système en a (sinon la liaison explicite échoue), et une pause entre deux essais : une
        // liaison ratée libère ses sockets de façon asynchrone.
        let attempts: &[bool] = if std::net::UdpSocket::bind("[::]:0").is_ok() { &[true, false] } else { &[false] };
        for (i, &v6) in attempts.iter().enumerate() {
            if i > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            }
            match bind(secret.clone(), alpns.clone(), Some((p, v6)), lookup.clone()).await {
                Ok(ep) => return Ok(ep),
                Err(e) => tracing::warn!(port = p, v6, "port UDP fixe indisponible : {e}"),
            }
        }
    }
    bind(secret, alpns, None, lookup).await
}

/// Plage des ports UDP fixes tirés au premier lancement : sous les plages éphémères de Linux (32768+) et de Windows
/// (49152+), donc rarement prise par une connexion sortante, et loin de 25565 (Minecraft).
const PORT_MIN: u16 = 30000;
const PORT_SPAN: u16 = 2700;

/// Pur : port UDP tiré d'octets aléatoires, dans la plage ci-dessus.
pub fn port_from_entropy(b: [u8; 2]) -> u16 {
    PORT_MIN + u16::from_le_bytes(b) % PORT_SPAN
}

/// Port UDP fixe de l'appareil : relu dans `dir/udp_port`, sinon tiré au hasard et enregistré (premier lancement). Un
/// contenu illisible ou hors plage est remplacé. Le port ne change donc plus à chaque démarrage : les adresses que les
/// amis ont mémorisées (et celle ouverte sur la box) restent valables.
pub fn load_or_pick_port(dir: &std::path::Path) -> u16 {
    let file = dir.join("udp_port");
    let saved = std::fs::read_to_string(&file).ok().and_then(|t| t.trim().parse::<u16>().ok());
    if let Some(p) = saved.filter(|p| (PORT_MIN..PORT_MIN + PORT_SPAN).contains(p)) {
        return p;
    }
    let k = SecretKey::generate().to_bytes();
    let p = port_from_entropy([k[0], k[1]]);
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(&file, p.to_string());
    p
}

// ---------- classes d'adresses ----------

/// Rang d'une adresse IP : les plus joignables de l'extérieur d'abord.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AddrClass {
    /// Adresse ouverte sur la box (UPnP / NAT-PMP / PCP).
    Mapped,
    /// IPv6 globale.
    GlobalV6,
    /// IPv4 publique (joignable directement si rien ne la filtre).
    PublicV4,
    /// Réseau local : IPv4 privée, CGNAT (100.64/10), IPv6 ULA.
    Private,
    /// Lien local (169.254/16, fe80::/10).
    LinkLocal,
    /// Loopback, non spécifiée, multicast : inutile hors de cette machine.
    Loopback,
}

/// Classe une adresse IP (jamais [`AddrClass::Mapped`] : cela dépend de l'endpoint).
pub fn classify(ip: IpAddr) -> AddrClass {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            if v4.is_loopback() || v4.is_unspecified() || v4.is_multicast() || v4.is_broadcast() {
                AddrClass::Loopback
            } else if v4.is_link_local() {
                AddrClass::LinkLocal
            } else if v4.is_private() || (o[0] == 100 && (64..128).contains(&o[1])) || o[0] == 0 {
                AddrClass::Private
            } else {
                AddrClass::PublicV4
            }
        }
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            if v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() {
                AddrClass::Loopback
            } else if first & 0xffc0 == 0xfe80 {
                AddrClass::LinkLocal
            } else if first & 0xfe00 == 0xfc00 {
                AddrClass::Private
            } else {
                AddrClass::GlobalV6
            }
        }
    }
}

/// Une adresse joignable de l'extérieur sans NAT : IPv6 globale ou IPv4 publique.
pub fn is_public(ip: IpAddr) -> bool {
    matches!(classify(ip), AddrClass::GlobalV6 | AddrClass::PublicV4)
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- réseau (loopback) ---

    /// Non-régression #55 : l'endpoint n'a ni relais (aucun relais n0, aucun relais du tout) ni service de
    /// découverte (n0, pkarr, DNS) : il ne publie rien, n'interroge aucun annuaire et ne contacte aucun relais.
    #[tokio::test]
    async fn endpoint_has_no_relay_and_no_address_lookup() {
        let ep = build_endpoint(SecretKey::generate(), vec![], None).await.unwrap();
        use iroh::Watcher as _;
        assert!(ep.home_relay_status().get().is_empty(), "aucun relais attendu");
        assert!(ep.addr().relay_urls().next().is_none(), "aucun relais d'attache");
        assert!(ep.address_lookup().unwrap().is_empty(), "aucun service de découverte attendu");
        ep.close().await;
    }

    /// Avec la DHT : un seul service de découverte (la DHT Mainline), et toujours aucun relais.
    #[tokio::test]
    async fn endpoint_with_dht_has_one_lookup_and_no_relay() {
        let ep = build_endpoint_with(SecretKey::generate(), vec![], None, Lookup::Dht).await.unwrap();
        use iroh::Watcher as _;
        assert!(ep.home_relay_status().get().is_empty(), "aucun relais attendu");
        assert_eq!(ep.address_lookup().unwrap().len(), 1, "la DHT seule");
        ep.close().await;
    }

    #[test]
    fn classes_d_adresses() {
        use AddrClass::*;
        let c = |s: &str| classify(s.parse().unwrap());
        assert_eq!(c("2a01:e0a::1"), GlobalV6);
        assert_eq!(c("8.8.8.8"), PublicV4);
        for p in ["10.1.2.3", "172.16.0.1", "192.168.1.2", "100.64.0.1", "100.127.255.1", "fd12:3456::1"] {
            assert_eq!(c(p), Private, "{p}");
        }
        assert_eq!(c("100.128.0.1"), PublicV4, "hors du bloc CGNAT");
        assert_eq!(c("169.254.1.1"), LinkLocal);
        assert_eq!(c("fe80::1"), LinkLocal);
        for l in ["127.0.0.1", "::1", "0.0.0.0", "::", "ff02::1", "224.0.0.1"] {
            assert_eq!(c(l), Loopback, "{l}");
        }
        assert!(
            Mapped < GlobalV6
                && GlobalV6 < PublicV4
                && PublicV4 < Private
                && Private < LinkLocal
                && LinkLocal < Loopback
        );
        assert!(is_public("2001:db8::1".parse().unwrap()) && is_public("93.184.216.34".parse().unwrap()));
        assert!(!is_public("192.168.1.2".parse().unwrap()) && !is_public("fe80::1".parse().unwrap()));
    }

    #[test]
    fn port_fixe_persiste_et_dans_la_plage() {
        for b in [[0, 0], [255, 255], [1, 2]] {
            let p = port_from_entropy(b);
            assert!((PORT_MIN..PORT_MIN + PORT_SPAN).contains(&p), "{p}");
        }
        let dir = tempfile::tempdir().unwrap();
        let first = load_or_pick_port(dir.path());
        assert_eq!(load_or_pick_port(dir.path()), first, "le même port au démarrage suivant");
        assert_eq!(std::fs::read_to_string(dir.path().join("udp_port")).unwrap(), first.to_string());
        // Fichier illisible ou hors plage : remplacé par un port valide, puis stable.
        std::fs::write(dir.path().join("udp_port"), "80").unwrap();
        let fixed = load_or_pick_port(dir.path());
        assert!((PORT_MIN..PORT_MIN + PORT_SPAN).contains(&fixed));
        assert_eq!(load_or_pick_port(dir.path()), fixed);
    }

    /// Port fixe : le même port est repris au redémarrage ; occupé, repli sur un port libre sans échec.
    #[tokio::test]
    async fn port_fixe_puis_repli_si_occupe() {
        let k = SecretKey::generate().to_bytes();
        let free = port_from_entropy([k[0], k[1]]);
        let ep = build_endpoint(SecretKey::generate(), vec![], Some(free)).await.unwrap();
        let v4 = ep.bound_sockets().into_iter().find(|s| s.is_ipv4()).unwrap();
        assert_eq!(v4.port(), free, "le port demandé est utilisé");
        // Même port encore occupé par `ep` : repli sur un autre port libre.
        let other = build_endpoint(SecretKey::generate(), vec![], Some(free)).await.unwrap();
        let v4b = other.bound_sockets().into_iter().find(|s| s.is_ipv4()).unwrap();
        assert_ne!(v4b.port(), free, "port occupé : repli sur un port libre");
        other.close().await;
        ep.close().await;
    }
}
