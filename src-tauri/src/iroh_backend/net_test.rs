//! Test réseau : joignabilité de l'appareil (adresses publiques, IPv6).

use std::net::SocketAddr;
use std::time::Duration;

use p2p_lib::relay;

use super::IrohBackend;
use crate::p2p_backend::NetTest;

/// Durée maximale d'attente de l'ouverture du port sur la box.
const NET_TEST_WAIT: Duration = Duration::from_secs(5);

/// Pur : (IPv6 globale présente, IPv4 publique présente) parmi les adresses de l'endpoint. Une IPv4 publique portée
/// directement par l'appareil (sans NAT) est joignable comme une IPv6 ; un pare-feu peut encore la filtrer.
pub fn public_addr_flags(addrs: &[SocketAddr]) -> (bool, bool) {
    let has = |class: relay::AddrClass| addrs.iter().any(|a| relay::classify(a.ip()) == class);
    (has(relay::AddrClass::GlobalV6), has(relay::AddrClass::PublicV4))
}

impl IrohBackend {
    /// Ce qui rend l'appareil joignable sans aucun tiers : une adresse publique (IPv6 globale, IPv4 publique) ou un port
    /// ouvert sur la box.
    pub(super) async fn net_test_impl(&self) -> NetTest {
        let ips: Vec<SocketAddr> = self.endpoint.addr().ip_addrs().copied().collect();
        let (ipv6, ipv4_public) = public_addr_flags(&ips);
        let deadline = tokio::time::Instant::now() + NET_TEST_WAIT;
        let port_mapped = loop {
            let mapped = self.portmap.as_ref().is_some_and(|p| p.external().is_some());
            if mapped || self.portmap.is_none() || tokio::time::Instant::now() >= deadline {
                break mapped;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        };
        NetTest { ipv6, ipv4_public, port_mapped }
    }
}
