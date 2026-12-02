//! Fichiers de configuration du serveur (EULA, propriétés, port) et mémoire allouée.

use super::*;

/// Contenu de `eula.txt` (à n'écrire qu'après l'acceptation de l'EULA Minecraft par l'utilisateur).
pub fn eula_text() -> &'static str {
    "#En écrivant TRUE ci-dessous, vous acceptez l'EULA de Minecraft (https://aka.ms/MinecraftEULA).\neula=true\n"
}

/// Vrai si `<dir>/eula.txt` contient `eula=true`.
pub fn eula_accepted(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join("eula.txt"))
        .map(|t| t.lines().any(|l| l.trim().eq_ignore_ascii_case("eula=true")))
        .unwrap_or(false)
}

/// Réglages imposés à `server.properties` : en ligne (comptes Mojang vérifiés), local seulement (les amis passent par
/// le tunnel), port choisi, monde `world`, et ni RCON ni `query` (deux ports que le pilotage par l'entrée standard rend
/// inutiles, et qui écoutent sur toutes les interfaces quand ils sont activés).
pub fn render_server_properties(existing: &str, port: u16) -> String {
    // Liste blanche forcée éteinte : sans `whitelist.json` alimenté depuis les profils Minecraft des membres (#97), un
    // pack qui l'active refuserait tout le monde, hôte compris. L'accès est filtré par le tunnel (membres seulement).
    // Distance de simulation à 8 (§ 6.3) : environ un tiers de chunks actifs en moins que les 10 par défaut.
    let forced: [(&str, String); 9] = [
        ("online-mode", "true".into()),
        ("server-ip", "127.0.0.1".into()),
        ("server-port", port.to_string()),
        ("level-name", "world".into()),
        ("enable-rcon", "false".into()),
        ("enable-query", "false".into()),
        ("white-list", "false".into()),
        ("enforce-whitelist", "false".into()),
        ("simulation-distance", "8".into()),
    ];
    crate::hearth::netguard::rewrite_properties(existing, &forced)
}

/// Options Java du serveur : plafond `ram_mb`, 1 Go au plus au départ, G1 à pauses courtes (comme le jeu) et mémoire
/// rendue au système au repos (Java 12 et plus, [`crate::instance::idle_heap_release_args`]).
pub fn server_jvm_args(ram_mb: u32, java_major: u32) -> Vec<String> {
    let mut a = vec![format!("-Xmx{ram_mb}M"), format!("-Xms{}M", ram_mb.min(1024))];
    a.extend(
        ["-XX:+UseG1GC", "-XX:+ParallelRefProcEnabled", "-XX:MaxGCPauseMillis=130", "-XX:+DisableExplicitGC"]
            .map(String::from),
    );
    a.extend(crate::instance::idle_heap_release_args(Some(java_major)));
    a
}

/// Un port TCP libre sur 127.0.0.1 (fenêtre de course minime entre ce choix et l'ouverture par le serveur).
pub fn free_port() -> Result<u16> {
    let l = TcpListener::bind(("127.0.0.1", 0))?;
    Ok(l.local_addr()?.port())
}

/// Mémoire minimale et maximale du serveur de groupe (Mo).
pub const SERVER_RAM_MIN_MB: u32 = 1024;
pub const SERVER_RAM_MAX_MB: u32 = 8192;
/// Marge laissée au système, au lanceur et à sa fenêtre web en plus du jeu et du serveur (Mo).
pub(super) const RESERVED_MB: u64 = 3072;

/// Mémoire du serveur de groupe (Mo), pour un client réglé à `client_mb`. Le serveur et le jeu tournent sur le même PC :
/// la moitié de la mémoire du jeu (entre 1 et 8 Go), sans dépasser ce qui reste une fois le jeu et 3 Go de marge retirés de la
/// mémoire physique (jamais moins de 1 Go). Mémoire physique inconnue : la moitié du jeu, sans autre borne.
pub fn server_ram_mb(client_mb: u32, physical_mb: Option<u64>) -> u32 {
    let base = (client_mb / 2).clamp(SERVER_RAM_MIN_MB, SERVER_RAM_MAX_MB);
    let Some(phys) = physical_mb else { return base };
    let room = phys.saturating_sub(client_mb as u64).saturating_sub(RESERVED_MB);
    base.min(u32::try_from(room).unwrap_or(u32::MAX)).max(SERVER_RAM_MIN_MB)
}

/// Avertissement (langage courant) quand, serveur et jeu additionnés, on dépasse 85 % de la mémoire physique malgré la
/// réduction de `server_ram_mb`. `None` : tout tient, ou mémoire physique inconnue.
pub fn ram_pressure_warning(client_mb: u32, server_mb: u32, physical_mb: Option<u64>) -> Option<String> {
    let phys = physical_mb.filter(|p| *p > 0)?;
    let used = client_mb as u64 + server_mb as u64;
    (used * 100 > phys * 85).then(|| {
        format!(
            "Ton PC a {} Go de mémoire : le serveur et le jeu risquent d'en manquer. Baisse la mémoire du jeu dans les réglages de l'instance, ou ferme d'autres applications avant de jouer.",
            (phys + 512) / 1024
        )
    })
}
