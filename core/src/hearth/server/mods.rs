//! Mods du serveur : retirer ceux qui ne servent qu'au client.

use super::*;

/// Prise en charge d'un côté, comme les métadonnées Modrinth (`client_side`, `server_side`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Required,
    Optional,
    Unsupported,
}

impl Side {
    /// `required`, `optional` ou `unsupported` ; toute autre valeur (ou `unknown`) donne `None`.
    pub fn parse(s: &str) -> Option<Side> {
        match s.trim().to_ascii_lowercase().as_str() {
            "required" => Some(Side::Required),
            "optional" => Some(Side::Optional),
            "unsupported" => Some(Side::Unsupported),
            _ => None,
        }
    }
}

/// Identifiants de mods connus pour ne servir qu'au client (rendu, minimap, interface). Dernier recours, quand ni
/// Modrinth ni le jar ne le déclarent.
pub const KNOWN_CLIENT_ONLY: &[&str] = &[
    "sodium",
    "sodiumextra",
    "sodium-extra",
    "reeses_sodium_options",
    "reeses-sodium-options",
    "iris",
    "irisshaders",
    "embeddium",
    "embeddiumplus",
    "rubidium",
    "oculus",
    "modmenu",
    "dynamic_fps",
    "dynamicfps",
    "entityculling",
    "immediatelyfast",
    "moreculling",
    "continuity",
    "lambdynamiclights",
    "zoomify",
    "fabricskyboxes",
    "betterf3",
    "xaerominimap",
    "xaeroworldmap",
    "journeymap-client",
    "replaymod",
    "tweakeroo",
    "litematica",
    "minihud",
    "itemscroller",
    "malilib",
    "notenoughanimations",
    "skinlayers3d",
    "3dskinlayers",
    "badoptimizations",
    "presencefootsteps",
    "freecam",
];

/// Ce qu'on sait d'un jar du dossier `mods`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModSideInfo {
    pub file_name: String,
    /// Identifiants des mods contenus dans le jar.
    pub mod_ids: Vec<String>,
    /// `server_side` de Modrinth, si le mod en vient et que la valeur est connue.
    pub server_side: Option<Side>,
    /// Le jar se déclare lui-même client seulement (`environment` de Fabric/Quilt, dépendance `side = "CLIENT"`).
    pub declares_client_only: bool,
    /// Identifiants dont le jar dépend obligatoirement (pour retirer les addons d'un mod qu'on ne charge pas).
    pub requires: Vec<String>,
}

/// Décision pour un mod : `Some(raison)` s'il faut l'écarter du serveur.
///
/// Ordre : la donnée explicite de Modrinth l'emporte (`unsupported` écarte, `required`/`optional` garde) ; sinon la
/// déclaration du jar ; sinon la liste [`KNOWN_CLIENT_ONLY`].
pub fn client_only_reason(info: &ModSideInfo) -> Option<String> {
    if let Some(reason) = voice_chat_reason(info) {
        return Some(reason);
    }
    if let Some(id) = info.mod_ids.iter().find(|id| NOT_FOR_GROUP_SERVER.iter().any(|k| k.eq_ignore_ascii_case(id))) {
        return Some(format!(
            "{id} publie un monde solo sur Internet : inutile sur un serveur de groupe, qui passe par le tunnel"
        ));
    }
    match info.server_side {
        Some(Side::Unsupported) => return Some("Modrinth : ne fonctionne pas côté serveur".into()),
        Some(Side::Required | Side::Optional) => return None,
        None => {}
    }
    if info.declares_client_only {
        return Some("le mod se déclare client seulement".into());
    }
    info.mod_ids
        .iter()
        .find(|id| KNOWN_CLIENT_ONLY.iter().any(|k| k.eq_ignore_ascii_case(id)))
        .map(|id| format!("mod client connu : {id}"))
}

/// Mods qui ouvrent un monde au public par leur propre relais (e4mc) : sur un serveur de groupe ils font doublon avec le
/// tunnel, ouvrent des ports UDP, et une version décalée fait planter le serveur à l'arrivée d'un joueur. Toujours écartés,
/// quelle que soit la donnée de Modrinth.
pub(super) const NOT_FOR_GROUP_SERVER: &[&str] = &["e4mc", "e4mc_minecraft"];

/// Le chat vocal n'est pas chargé côté serveur : le tunnel ne transporte pas l'UDP, et Simple Voice Chat ouvre un port
/// UDP sur toutes les interfaces. Écarte aussi ses addons (sans lui, le serveur refuserait de démarrer). Prime sur la
/// donnée de Modrinth : même « requis » côté serveur, il n'a pas sa place ici.
pub(super) fn voice_chat_reason(info: &ModSideInfo) -> Option<String> {
    use crate::hearth::netguard::{is_voice_chat_id, VOICE_UNSUPPORTED};
    if info.mod_ids.iter().any(|id| is_voice_chat_id(id)) {
        return Some(VOICE_UNSUPPORTED.into());
    }
    info.requires.iter().any(|id| is_voice_chat_id(id)).then(|| format!("{VOICE_UNSUPPORTED} (addon du chat vocal)"))
}

/// Mod écarté, avec la raison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedMod {
    pub file_name: String,
    pub reason: String,
}

/// Résultat du tri.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModFilter {
    pub kept: Vec<String>,
    pub skipped: Vec<SkippedMod>,
}

/// Sépare les mods à garder de ceux à écarter. Fonction pure.
pub fn filter_server_mods(mods: &[ModSideInfo]) -> ModFilter {
    let mut out = ModFilter::default();
    for m in mods {
        match client_only_reason(m) {
            Some(reason) => out.skipped.push(SkippedMod { file_name: m.file_name.clone(), reason }),
            None => out.kept.push(m.file_name.clone()),
        }
    }
    out
}

pub(super) const MAX_META_BYTES: u64 = 1 << 20;

/// Lit les métadonnées d'un jar : identifiants de mods, et déclaration « client seulement » (`environment` de
/// `fabric.mod.json` ou `quilt.mod.json`, dépendance `minecraft` avec `side = "CLIENT"` de Forge/NeoForge).
pub fn jar_side_info(path: &Path) -> ModSideInfo {
    let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut info = ModSideInfo { file_name, ..ModSideInfo::default() };
    if let Some(meta) = crate::mod_meta::jar_meta(path) {
        info.mod_ids = meta.mods.iter().map(|m| m.id.clone()).collect();
        let forge_client = !meta.mods.is_empty()
            && meta
                .mods
                .iter()
                .all(|m| m.deps.iter().any(|d| d.id == "minecraft" && d.side.eq_ignore_ascii_case("CLIENT")));
        info.declares_client_only = forge_client;
        info.requires = meta
            .mods
            .iter()
            .flat_map(|m| m.deps.iter())
            .filter(|d| d.kind == crate::mod_meta::DepKind::Required)
            .map(|d| d.id.clone())
            .collect();
    }
    if !info.declares_client_only {
        info.declares_client_only = jar_environment_is_client(path);
    }
    info
}

pub(super) fn jar_environment_is_client(path: &Path) -> bool {
    let Ok(file) = std::fs::File::open(path) else { return false };
    let Ok(mut zip) = zip::ZipArchive::new(std::io::BufReader::new(file)) else { return false };
    for (name, pointer) in [("fabric.mod.json", "/environment"), ("quilt.mod.json", "/minecraft/environment")] {
        let Ok(entry) = zip.by_name(name) else { continue };
        let mut buf = Vec::new();
        if entry.take(MAX_META_BYTES).read_to_end(&mut buf).is_err() {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&buf) else { continue };
        if v.pointer(pointer).and_then(Value::as_str) == Some("client") {
            return true;
        }
    }
    false
}

/// Recopie dans `server_mods` les jars de `pack_mods` qui servent côté serveur, et retire de `server_mods` les jars
/// qui n'y ont plus leur place. `modrinth_server_side` : `server_side` connu par nom de fichier.
pub fn sync_server_mods(
    pack_mods: &Path,
    server_mods: &Path,
    modrinth_server_side: &HashMap<String, Side>,
) -> Result<ModFilter> {
    std::fs::create_dir_all(server_mods)?;
    let mut infos = Vec::new();
    match std::fs::read_dir(pack_mods) {
        Ok(rd) => {
            for e in rd {
                let e = e?;
                let p = e.path();
                if !e.file_type()?.is_file()
                    || p.extension().and_then(|x| x.to_str()).is_none_or(|x| !x.eq_ignore_ascii_case("jar"))
                {
                    continue;
                }
                let mut info = jar_side_info(&p);
                info.server_side = modrinth_server_side.get(&info.file_name).copied();
                infos.push(info);
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    infos.sort_by(|a, b| a.file_name.cmp(&b.file_name));
    let filter = filter_server_mods(&infos);
    for name in &filter.kept {
        let dst = server_mods.join(name);
        let src = pack_mods.join(name);
        let same = match (std::fs::metadata(&src), std::fs::metadata(&dst)) {
            (Ok(a), Ok(b)) => a.len() == b.len() && a.modified().ok() == b.modified().ok(),
            _ => false,
        };
        if !same {
            // Lien dur d'abord : aucun octet recopié (un gros pack pèse des centaines de Mo). Autre disque : copie.
            let _ = std::fs::remove_file(&dst);
            if std::fs::hard_link(&src, &dst).is_err() {
                std::fs::copy(&src, &dst)?;
                // La date de la source est reprise : une recopie identique n'est pas refaite au passage suivant.
                if let Ok(t) = std::fs::metadata(&src).and_then(|m| m.modified()) {
                    if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&dst) {
                        let _ = f.set_modified(t);
                    }
                }
            }
        }
    }
    for e in std::fs::read_dir(server_mods)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        if e.file_type()?.is_file() && name.to_ascii_lowercase().ends_with(".jar") && !filter.kept.contains(&name) {
            std::fs::remove_file(e.path())?;
        }
    }
    Ok(filter)
}
