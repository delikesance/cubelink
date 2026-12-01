//! Agent LAN injecté dans la JVM : jar, arguments `-javaagent`, carte de correspondance, chemins sûrs.

use core_lib::launch_args::LaunchVersion;
use core_lib::types::{Instance, Loader};

use crate::state::{lock, AppState};

/// Libère `AppState.game` à la fin de la tâche de lancement.
/// Agent qui ouvre le monde solo au réseau local (voir `core/resources/lan-agent`) : actif pour les instances
/// `Own` si `Settings.lan_auto`. Jar : `CUBELINK_LAN_AGENT` sinon la ressource Tauri. En mode test, seulement si
/// `CUBELINK_LAN_AGENT` est défini (les e2e ne chargent pas l'agent).
///
/// Invité (`join` = hôte:port du tunnel) : le même jar est chargé en mode `join=` (aucune ouverture de monde) ; il ne
/// fait que relancer la connexion si le `--quickPlayMultiplayer` du jeu n'est pas parti (voir `LanAgent.joinLoop`).
pub(super) fn lan_agent_jar(st: &AppState, own: bool, join: Option<&(String, u16)>) -> Option<std::path::PathBuf> {
    let env = std::env::var_os("CUBELINK_LAN_AGENT").map(std::path::PathBuf::from);
    if crate::test_hooks::hooks().test_mode && env.is_none() {
        return None;
    }
    if st.lan_agent_off.load(std::sync::atomic::Ordering::SeqCst)
        || (join.is_none() && (!own || !st.settings_get().lan_auto))
    {
        return None;
    }
    let p = env.or_else(|| lock(&st.lan_agent).clone())?;
    // La JVM refuse un `-javaagent` au format Windows étendu (préfixe verbatim, renvoyé par le résolveur de
    // ressources Tauri) : « FATAL ERROR … appending to system class path failed ». On passe un chemin classique.
    let p = plain_windows_path(&p);
    p.is_file().then_some(p)
}

/// Argument `-javaagent` complet pour ce jar (options d'invité ou de test comprises).
pub(super) fn lan_agent_arg(jar: &std::path::Path, join: Option<&(String, u16)>) -> String {
    let a = javaagent_arg(jar, None);
    if let Some((host, port)) = join {
        return with_join(a, host, *port);
    }
    let flag = std::env::var("CUBELINK_LAN_NOAUTH").ok();
    with_test_noauth(a, noauth_enabled(crate::test_hooks::hooks().test_mode, flag.as_deref()))
}

/// Faut-il injecter l'agent LAN ? `Err(raison)` sinon (journalisée). Pure, testable.
/// - `java_major` : Java qui lance le jeu (`None` si inconnu) ; `jar_min_java` : Java minimal du jar (`lan_map::jar_min_java`) ;
/// - legacy (MC < 1.13) : hôte Forge avec table SRG uniquement (l'invité n'a pas besoin de l'agent : `--server/--port`) ;
/// - moderne (≥ 1.13, version non reconnue comprise) : inchangé.
pub(crate) fn agent_supported(
    java_major: Option<u32>,
    jar_min_java: u32,
    mc_version: &str,
    loader: Loader,
    join: bool,
    has_srg_table: bool,
) -> Result<(), &'static str> {
    let legacy = core_lib::lan_map::is_legacy(mc_version);
    match java_major {
        Some(j) if j < 8 => return Err("Java < 8"),
        Some(j) if j < jar_min_java => return Err("le jar de l'agent exige une Java plus récente"),
        None if legacy => return Err("version de Java inconnue (Minecraft legacy)"),
        _ => {}
    }
    if legacy {
        if join {
            return Err("invité legacy : --server/--port suffit");
        }
        if loader != Loader::Forge {
            return Err("Minecraft < 1.13 : seul Forge est géré");
        }
        if !has_srg_table {
            return Err("pas de table SRG pour cette version");
        }
    }
    Ok(())
}

/// TEST UNIQUEMENT : l'option `noauth` de l'agent (serveur LAN sans verification de session) n'est possible
/// qu'en mode test (`CUBELINK_TEST_MODE=1`) ET avec `CUBELINK_LAN_NOAUTH=1`. Jamais un réglage utilisateur.
pub(crate) fn noauth_enabled(test_mode: bool, env: Option<&str>) -> bool {
    test_mode && env == Some("1")
}

/// Ajoute la table de noms `map=` à l'argument (`=` si c'est la première option, `,` sinon).
pub(crate) fn with_map(arg: String, map: &std::path::Path) -> String {
    let sep = if arg.contains('=') { "," } else { "=" };
    format!("{arg}{sep}map={}", plain_windows_path(map).display())
}

/// Option `join=<hôte>:<port>` de l'agent (mode invité). L'hôte est le tunnel local : seuls `[A-Za-z0-9.-]` passent.
pub(crate) fn with_join(arg: String, host: &str, port: u16) -> String {
    let host: String = host.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-').collect();
    format!("{arg}=join={host}:{port}")
}

pub(crate) fn with_test_noauth(arg: String, enabled: bool) -> String {
    if !enabled {
        return arg;
    }
    match arg.find('=') {
        Some(i) => format!("{}noauth,{}", &arg[..=i], &arg[i + 1..]),
        None => format!("{arg}=noauth"),
    }
}

/// Argument JVM exact produit en production : `-javaagent:<jar>[=map=<table>]`, chemins sans préfixe verbatim.
pub(crate) fn javaagent_arg(jar: &std::path::Path, map: Option<&std::path::Path>) -> String {
    let jar = ascii_safe_path(&plain_windows_path(jar));
    let mut a = format!("-javaagent:{}", jar.display());
    if let Some(m) = map {
        a.push_str(&format!("=map={}", ascii_safe_path(&plain_windows_path(m)).display()));
    }
    a
}

/// La JVM Windows lit l'option `-javaagent` dans la page de code ANSI : un chemin avec des caractères hors de cette
/// page (CJK, cyrillique sur une Windows occidentale…) donne « Error opening zip file or JAR manifest missing ».
/// Un chemin non ASCII est donc copié sous un dossier ASCII (temp, `%PUBLIC%`, `%ProgramData%`) ; sinon renvoyé tel quel.
pub(crate) fn ascii_safe_path(p: &std::path::Path) -> std::path::PathBuf {
    if p.to_string_lossy().is_ascii() {
        return p.to_path_buf();
    }
    let Some(name) = p.file_name().map(|n| n.to_string_lossy().into_owned()).filter(|n| n.is_ascii()) else {
        return p.to_path_buf();
    };
    let mut bases = vec![std::env::temp_dir()];
    bases.extend(["PUBLIC", "ProgramData"].iter().filter_map(|k| std::env::var_os(k).map(std::path::PathBuf::from)));
    for b in bases {
        let dir = b.join("cubelink-lan");
        if !dir.to_string_lossy().is_ascii() {
            continue;
        }
        let dest = dir.join(&name);
        let same = match (std::fs::metadata(p), std::fs::metadata(&dest)) {
            (Ok(a), Ok(b)) => a.len() == b.len(),
            _ => false,
        };
        if same || (std::fs::create_dir_all(&dir).is_ok() && std::fs::copy(p, &dest).is_ok()) {
            return dest;
        }
    }
    p.to_path_buf()
}

/// Retire le préfixe Windows étendu (`\\?\` ou `\\?\UNC\`) d'un chemin ; sans effet sur les autres chemins.
pub(crate) fn plain_windows_path(p: &std::path::Path) -> std::path::PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        std::path::PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        std::path::PathBuf::from(rest)
    } else {
        p.to_path_buf()
    }
}

/// Table SRG embarquée (Forge 1.7.10 à 1.12.2) ; illisible : journalisé, `None`.
fn srg_map(dir: &std::path::Path, minecraft: &str) -> Option<std::path::PathBuf> {
    match core_lib::lan_map::ensure_srg_map(dir, minecraft) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!("LAN: table SRG illisible ({e})");
            None
        }
    }
}

/// Jar « intermediary » de Fabric / Quilt dans les bibliothèques de la version, s'il est présent sur le disque.
fn intermediary_jar(libs: &[serde_json::Value], libs_dir: &std::path::Path) -> Option<std::path::PathBuf> {
    libs.iter()
        .filter_map(|l| l.get("name")?.as_str())
        .find(|n| n.starts_with("net.fabricmc:intermediary:"))
        .and_then(|n| core_lib::mojang::libraries::maven_path(n).ok())
        .map(|rel| libs_dir.join(rel))
        .filter(|j| j.is_file())
}

/// Fichier de correspondance de noms pour l'agent LAN (`core_lib::lan_map`), ou `None` quand les noms Mojang
/// suffisent (NeoForge, Minecraft 26.x) ou ne sont pas gérés (Forge : non vérifié). Toute erreur est journalisée
/// et rend `None` : l'agent signale alors lui-même dans `latest.log` qu'il ne trouve pas les noms.
pub(super) async fn lan_map_path(
    st: &AppState,
    inst: &Instance,
    version: &LaunchVersion,
    libs_dir: &std::path::Path,
) -> Option<std::path::PathBuf> {
    use core_lib::lan_map::{ensure_lanmap, pick_runtime, Runtime};
    let (downloads, libs) = match version {
        LaunchVersion::Vanilla(v) => (&v.downloads, &v.libraries),
        LaunchVersion::Merged(m) => (&m.downloads, &m.libraries),
    };
    let dir = st.paths.root.join("lanmap");
    // Forge 1.7.10 → 1.12.2 : table SRG embarquée (aucun téléchargement).
    if pick_runtime(inst.loader.loader, &inst.minecraft, downloads.client_mappings.is_some()) == Some(Runtime::Srg) {
        return srg_map(&dir, &inst.minecraft);
    }
    // Jeu non obfusqué (26.x) : pas de mappings Mojang, les noms Mojang directs suffisent, aucune traduction.
    downloads.client_mappings.as_ref()?;
    let (runtime, inter) = match inst.loader.loader {
        Loader::Vanilla => (Runtime::Official, None),
        Loader::Fabric | Loader::Quilt => match intermediary_jar(libs, libs_dir) {
            Some(j) => (Runtime::Intermediary, Some(j)),
            None => {
                tracing::warn!("LAN: jar intermediary introuvable, noms Fabric non traduits");
                return None;
            }
        },
        Loader::NeoForge | Loader::Forge => return None,
    };
    let mappings = downloads.client_mappings.as_ref()?; // absent : jeu non obfusqué (26.x)
    match ensure_lanmap(&dir, &core_lib::http::client(), &inst.minecraft, runtime, mappings, inter.as_deref()).await {
        Ok(p) => Some(p),
        Err(e) => {
            tracing::warn!("LAN: correspondance de noms indisponible ({e}), l'ouverture auto peut échouer");
            None
        }
    }
}

/// Argument `-javaagent` de l'agent LAN pour cette instance : jar présent, et JVM, loader et version qui le permettent.
pub(super) fn lan_agent_arg_for(
    st: &AppState,
    inst: &Instance,
    java: Option<u32>,
    join_server: Option<&(String, u16)>,
    own: bool,
) -> Option<String> {
    lan_agent_jar(st, own, join_server).and_then(|jar| {
        let has_srg = core_lib::lan_map::srg_table(&inst.minecraft).is_some();
        match agent_supported(
            java,
            core_lib::lan_map::jar_min_java(&jar),
            &inst.minecraft,
            inst.loader.loader,
            join_server.is_some(),
            has_srg,
        ) {
            Ok(()) => Some(lan_agent_arg(&jar, join_server)),
            Err(why) => {
                tracing::warn!(
                    "LAN: agent non injecté ({why}) : {} {:?}, Java {java:?}",
                    inst.minecraft,
                    inst.loader.loader
                );
                None
            }
        }
    })
}
