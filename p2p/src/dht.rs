//! Découverte d'adresses par la DHT Mainline, le réseau BitTorrent (#136).
//!
//! Chaque appareil publie ses adresses IP dans un enregistrement signé par sa clé (pkarr, BEP 44) et retrouve celles
//! d'un ami à partir de sa seule clé publique : le code ami n'a plus besoin de porter d'adresses, et un ami dont l'IP a
//! changé se retrouve sans nouveau code. Aucun relais ni serveur du projet : des nœuds DHT ordinaires (ceux de tous les
//! clients BitTorrent) stockent l'enregistrement.
//!
//! Ce que cela révèle : l'enregistrement n'est pas chiffré. Tout nœud de la DHT qui le stocke ou le récolte voit la clé
//! publique de l'appareil, ses adresses publiées et l'heure de leurs mises à jour ; quiconque connaît la clé (amis,
//! anciens amis, qui a vu le code ami) peut le lire. D'où [`is_publishable`] : seulement les adresses joignables
//! depuis Internet (IPv6 globale, IPv4 publique, port ouvert sur la box), jamais le réseau local, un VPN ni le CGNAT.

use std::borrow::Cow;
use std::net::{IpAddr, SocketAddr};

use iroh::address_lookup::AddrFilter;
use iroh::TransportAddr;
pub use iroh_mainline_address_lookup::DhtAddressLookup;

use crate::relay::{classify, AddrClass};

/// Pur : vrai pour une adresse d'interface virtuelle (pont Docker, k3s, VM) : IPv4 privée en `.0` ou `.1`, adresse que
/// prend la machine sur le pont qu'elle crée. Une machine sur un vrai réseau local reçoit une autre adresse de la box.
pub fn is_bridge_addr(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => classify(ip) == AddrClass::Private && matches!(v4.octets()[3], 0 | 1),
        IpAddr::V6(_) => false,
    }
}

/// Pur : adresse publiable, c'est-à-dire joignable depuis Internet : IPv6 globale (hors IPv4 encapsulée et plages
/// spéciales) ou IPv4 publique (dont l'adresse ouverte sur la box). Jamais d'adresse de réseau local, de VPN ni de
/// CGNAT : l'enregistrement est lisible par tout nœud de la DHT, elles n'y ont rien à faire.
pub fn is_publishable(addr: &SocketAddr) -> bool {
    match addr.ip() {
        IpAddr::V6(v6) if v6.to_ipv4_mapped().is_some() || v6.segments()[0] & 0xffc0 == 0xfec0 => false,
        ip => matches!(classify(ip), AddrClass::Mapped | AddrClass::GlobalV6 | AddrClass::PublicV4),
    }
}

/// Filtre des adresses publiées dans la DHT (jamais de relais).
pub fn publish_filter() -> AddrFilter {
    AddrFilter::new(|addrs| {
        Cow::Owned(
            addrs
                .iter()
                .filter(|a| matches!(a, TransportAddr::Ip(s) if is_publishable(s)))
                .cloned()
                .collect(),
        )
    })
}

/// Service à donner au constructeur de l'endpoint : publie nos adresses (clé de l'endpoint) et résout celles des pairs.
pub fn address_lookup() -> iroh_mainline_address_lookup::Builder {
    DhtAddressLookup::builder()
        .addr_filter(publish_filter())
        .republish_delay(REPUBLISH_DELAY)
}

/// Republication : le service ne réessaie une publication ratée (réseau pas encore prêt au démarrage) qu'à ce rythme ;
/// 1 h par défaut laisserait l'appareil introuvable trop longtemps, plus souvent dévoilerait trop finement sa présence.
const REPUBLISH_DELAY: std::time::Duration = std::time::Duration::from_secs(15 * 60);

#[cfg(test)]
mod tests {
    use super::*;

    fn a(s: &str) -> SocketAddr {
        s.parse().unwrap()
    }

    #[test]
    fn publie_les_adresses_utiles_seulement() {
        for ok in ["[2a01:cb05::1]:30262", "93.184.216.34:30261"] {
            assert!(is_publishable(&a(ok)), "{ok}");
        }
        for ko in [
            "127.0.0.1:1",
            "[::1]:1",
            "[fe80::1]:1",
            "169.254.1.1:1",
            "10.42.0.1:30261",
            "10.42.0.0:30261",
            "172.17.0.1:30261",
            "[fd00::5]:1",
            "192.168.1.19:30261",
            "10.0.0.42:30261",
            "100.101.102.103:41641",
            "[::ffff:10.0.0.1]:1",
            "[::ffff:93.184.216.34]:1",
            "[fec0::1]:1",
        ] {
            assert!(!is_publishable(&a(ko)), "{ko}");
        }
    }

    /// Réel (Internet, DHT BitTorrent) : B joint A par sa seule clé publique, sans aucune adresse ni relais.
    /// `cargo test -p cubelink-p2p --lib dht -- --ignored`.
    #[tokio::test]
    #[ignore = "réseau réel : DHT Mainline"]
    async fn reel_joindre_un_pair_par_sa_seule_cle() {
        use std::time::{Duration, Instant};
        const ALPN: &[u8] = b"cubelink/dht-test/0";
        let a = crate::relay::build_endpoint_with(
            iroh::SecretKey::generate(),
            vec![ALPN.to_vec()],
            None,
            crate::relay::Lookup::Dht,
        )
        .await
        .unwrap();
        let b = crate::relay::build_endpoint_with(iroh::SecretKey::generate(), vec![], None, crate::relay::Lookup::Dht)
            .await
            .unwrap();
        let a2 = a.clone();
        let acc = tokio::spawn(async move {
            let c = a2.accept().await.unwrap().await.unwrap();
            c.closed().await;
        });
        let start = Instant::now();
        // La publication de A attend l'amorçage de sa DHT : on réessaie jusqu'à 3 minutes.
        let conn = loop {
            match tokio::time::timeout(
                Duration::from_secs(20),
                b.connect(iroh::EndpointAddr::new(a.id()), ALPN),
            )
            .await
            {
                Ok(Ok(c)) => break c,
                r if start.elapsed() < Duration::from_secs(180) => {
                    eprintln!("pas encore ({:?}) : {r:?}", start.elapsed());
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
                r => panic!(
                    "A introuvable par la DHT après {:?} : {r:?}",
                    start.elapsed()
                ),
            }
        };
        eprintln!("joint par la DHT en {:?}", start.elapsed());
        conn.close(0u32.into(), b"ok");
        let _ = acc.await;
        b.close().await;
        a.close().await;
    }

    #[test]
    fn le_filtre_ne_garde_ni_relais_ni_pont() {
        let addrs = vec![
            TransportAddr::Ip(a("172.18.0.1:30061")),
            TransportAddr::Ip(a("[2001:861::561]:30062")),
            TransportAddr::Relay("https://relay.example./".parse().unwrap()),
        ];
        let kept = publish_filter().apply(&addrs).into_owned();
        assert_eq!(kept, vec![TransportAddr::Ip(a("[2001:861::561]:30062"))]);
    }
}
