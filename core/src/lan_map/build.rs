//! Construction et mise en cache de la table `lanmap`.

use super::*;
use crate::mojang::versions::{sha1_hex, DownloadInfo};
use crate::types::{Error, Result};
use std::path::{Path, PathBuf};

/// Construit le contenu du fichier de correspondance. `tiny` : requis pour `Runtime::Intermediary`.
pub fn build_lanmap(proguard: &str, tiny: Option<&str>, runtime: Runtime) -> Result<String> {
    if runtime == Runtime::Srg {
        return Err(Error::Invalid("les noms SRG viennent d'une table embarquée, pas de ProGuard".into()));
    }
    let p = parse_proguard(proguard);
    let t = match (runtime, tiny) {
        (Runtime::Intermediary, Some(text)) => Some(parse_tiny(text)?),
        (Runtime::Intermediary, None) => return Err(Error::Invalid("mappings intermediary absents".into())),
        _ => None,
    };
    let mut out = format!("# cubelink-lanmap {}\n", runtime.label());
    for (key, moj) in CLASSES {
        let c = p.classes.get(*moj).ok_or_else(|| Error::Invalid(format!("classe {moj} absente des mappings")))?;
        out.push_str(&format!("C {key} {}\n", runtime_type(moj, &p, t.as_ref())));
        let _ = c;
    }
    for (key, owner, name, nparams) in MEMBERS {
        // Intermediary nomme une méthode sur la classe qui la déclare : IntegratedServer hérite de MinecraftServer.
        let mut owners = vec![*owner];
        if owner.ends_with("IntegratedServer") {
            owners.push("net.minecraft.server.MinecraftServer");
        }
        let mut found: Option<(&PgMember, String)> = None;
        for o in owners {
            let Some(c) = p.classes.get(o) else { continue };
            let Some(m) = c.members.iter().find(|m| {
                m.name == *name && if *nparams < 0 { !m.method } else { m.method && m.params.len() as i32 == *nparams }
            }) else {
                continue;
            };
            let hit = match &t {
                None => Some(m.obf.clone()),
                Some(tiny) => {
                    let desc = if m.method {
                        format!(
                            "({}){}",
                            m.params.iter().map(|x| type_desc(x, &p)).collect::<String>(),
                            type_desc(&m.ret, &p)
                        )
                    } else {
                        type_desc(&m.ret, &p)
                    };
                    tiny.members.get(&(c.obf.replace('.', "/"), m.obf.clone(), desc)).cloned()
                }
            };
            match hit {
                Some(n) => {
                    found = Some((m, n));
                    break;
                }
                None if found.is_none() => found = Some((m, m.obf.clone())),
                None => {}
            }
        }
        let (m, runtime_name) =
            found.ok_or_else(|| Error::Invalid(format!("membre {owner}.{name} absent des mappings")))?;
        if m.method {
            out.push_str(&format!(
                "M {key} {runtime_name} {} {}\n",
                m.params.len(),
                runtime_type(&m.ret, &p, t.as_ref())
            ));
        } else {
            out.push_str(&format!("F {key} {runtime_name}\n"));
        }
    }
    Ok(out)
}

/// Lit `mappings/mappings.tiny` dans le jar `net.fabricmc:intermediary`.
pub fn read_intermediary_jar(jar: &Path) -> Result<String> {
    use std::io::Read;
    let f = std::fs::File::open(jar)?;
    let mut z = zip::ZipArchive::new(f).map_err(|e| Error::Invalid(format!("jar intermediary illisible : {e}")))?;
    let mut e =
        z.by_name("mappings/mappings.tiny").map_err(|e| Error::Invalid(format!("mappings.tiny absent : {e}")))?;
    let mut s = String::new();
    e.read_to_string(&mut s)?;
    Ok(s)
}

/// Fichier de correspondance en cache (créé au besoin) pour cette version de Minecraft et cet espace de noms.
/// `mappings` : `downloads.client_mappings` du JSON de version (vérifié par SHA-1). `intermediary_jar` : requis
/// pour `Runtime::Intermediary`.
pub async fn ensure_lanmap(
    cache_dir: &Path,
    http: &reqwest::Client,
    mc_version: &str,
    runtime: Runtime,
    mappings: &DownloadInfo,
    intermediary_jar: Option<&Path>,
) -> Result<PathBuf> {
    let safe: String =
        mc_version.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')).collect();
    let dest =
        cache_dir.join(format!("{safe}-{}-{}.map", runtime.label(), mappings.sha1.chars().take(8).collect::<String>()));
    if dest.is_file() {
        return Ok(dest);
    }
    let resp = http.get(&mappings.url).send().await.map_err(crate::http::net_error)?;
    if !resp.status().is_success() {
        return Err(Error::Network(format!("téléchargement des mappings : HTTP {}", resp.status().as_u16())));
    }
    let bytes = resp.bytes().await.map_err(crate::http::net_error)?;
    let actual = sha1_hex(&bytes);
    if !actual.eq_ignore_ascii_case(&mappings.sha1) {
        return Err(Error::Integrity { expected: mappings.sha1.clone(), actual });
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let tiny = match (runtime, intermediary_jar) {
        (Runtime::Intermediary, Some(j)) => Some(read_intermediary_jar(j)?),
        _ => None,
    };
    let map = tokio::task::spawn_blocking(move || build_lanmap(&text, tiny.as_deref(), runtime))
        .await
        .map_err(|_| Error::Other("calcul des mappings interrompu".into()))??;
    std::fs::create_dir_all(cache_dir)?;
    let tmp = dest.with_extension("map.tmp");
    std::fs::write(&tmp, map)?;
    std::fs::rename(&tmp, &dest)?;
    Ok(dest)
}

// ---- Forge legacy (SRG) : tables embarquées ----

include!(concat!(env!("OUT_DIR"), "/srg_tables.rs"));
