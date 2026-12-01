//! Fournisseurs de catalogue (Modrinth, CurseForge) et surcharges du mode test.

use core_lib::browse::Providers;
use core_lib::providers::curseforge::CfResolver;
use core_lib::providers::curseforge_api::CfApi;
use core_lib::providers::modrinth_api::ModrinthClient;

/// Clé factice envoyée au faux serveur CurseForge en mode test.
pub const TEST_CF_KEY: &str = "test-key";

/// Résolveur CurseForge (import de modpack) : en mode test, tout passe par `CUBELINK_TEST_CF_API`.
pub fn cf_resolver() -> CfResolver {
    match &crate::test_hooks::hooks().cf_api {
        Some(base) => CfResolver::with_base_url(base.clone()).with_api(base.clone(), TEST_CF_KEY),
        None => CfResolver::new(),
    }
}

pub(crate) fn providers() -> Providers {
    let h = crate::test_hooks::hooks();
    let ua = concat!("Cubelink/", env!("CARGO_PKG_VERSION"));
    let modrinth = match h.modrinth_base() {
        Some(u) => ModrinthClient::with_base_url(u, ua),
        None => ModrinthClient::new(ua),
    };
    let cf = match &h.cf_api {
        Some(b) => CfApi::with_base(b.clone(), TEST_CF_KEY),
        // Mode test sans faux CurseForge : pas de clé, donc jamais d'appel au vrai service.
        None if h.test_mode => CfApi::with_base("http://127.0.0.1:1", ""),
        None => CfApi::new(),
    };
    Providers { modrinth, cf, allow_loopback: h.test_mode }
}
