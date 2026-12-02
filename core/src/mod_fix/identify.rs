//! Identification des jars installés auprès de Modrinth et CurseForge.

use super::names::base_name;
use super::*;

#[derive(Clone, Default)]
pub(super) struct Hints {
    pub(super) pref: Option<BrowseSource>,
    /// (project_id, version_id) de dépendances obligatoires Modrinth.
    pub(super) mr_deps: Vec<(Option<String>, Option<String>)>,
    pub(super) cf_deps: Vec<u64>,
}

#[derive(Clone, Default)]
pub(super) struct Ident {
    pub(super) mr_project: Option<String>,
    pub(super) cf_mod: Option<u64>,
    pub(super) hints: Hints,
}

impl Ident {
    pub(super) fn preferred(&self) -> BrowseSource {
        self.hints.pref.unwrap_or(BrowseSource::Modrinth)
    }
}

pub(super) fn mr_hints(v: &Version) -> Hints {
    Hints {
        pref: Some(BrowseSource::Modrinth),
        mr_deps: v
            .dependencies
            .iter()
            .filter(|d| d.dependency_type == "required")
            .map(|d| (d.project_id.clone(), d.version_id.clone()))
            .collect(),
        cf_deps: Vec::new(),
    }
}

pub(super) fn cf_hints(f: &CfFile) -> Hints {
    Hints {
        pref: Some(BrowseSource::Curseforge),
        mr_deps: Vec::new(),
        cf_deps: f.dependencies.iter().filter(|d| d.relation_type == cfapi::REL_REQUIRED).map(|d| d.mod_id).collect(),
    }
}

pub(super) struct Ctx<'a> {
    pub(super) p: &'a Providers,
    pub(super) mc: &'a str,
    pub(super) loader: Loader,
    pub(super) loader_s: &'static str,
    pub(super) game_dir: &'a Path,
    pub(super) store_root: &'a Path,
    pub(super) index: &'a StoreIndex,
    pub(super) dl: &'a DlOptions,
    /// Jars actifs du pack et erreurs de départ (fichier, message) : sert à simuler un candidat dans le pack.
    pub(super) jars: &'a [(String, Arc<JarMeta>)],
    pub(super) baseline: HashSet<(String, String)>,
}

impl Ctx<'_> {
    /// Le candidat, placé dans le pack (à la place de `replace`), crée-t-il un problème qui n'existait pas ?
    /// Les dépendances absentes du candidat ne comptent pas : elles sont ajoutées au plan ensuite.
    pub(super) fn breaks_pack(&self, name: &str, meta: &Arc<JarMeta>, replace: Option<&str>) -> bool {
        !self.new_issues(name, meta, replace.into_iter().collect::<Vec<_>>().as_slice()).is_empty()
    }

    /// Erreurs nouvelles si `meta` (fichier `name`) entre dans le pack à la place de `replace`.
    pub(super) fn new_issues(&self, name: &str, meta: &Arc<JarMeta>, replace: &[&str]) -> Vec<ModIssue> {
        let mut jars: Vec<(String, Arc<JarMeta>)> =
            self.jars.iter().filter(|(f, _)| !replace.contains(&f.as_str())).cloned().collect();
        jars.push((name.to_string(), meta.clone()));
        let (issues, details) = mod_check::analyze(&jars, self.mc, self.loader_s);
        issues
            .into_iter()
            .filter(|i| i.severity == "error")
            .filter(|i| {
                if self.baseline.contains(&(i.file.clone(), i.message.clone())) {
                    return false;
                }
                let absent = i.kind == "missing_dep"
                    && details.get(&(i.file.clone(), i.message.clone())).is_some_and(|d| d.provider.is_none());
                !(absent && i.file == name)
            })
            .collect()
    }

    pub(super) fn mods_dir(&self) -> PathBuf {
        self.game_dir.join("mods")
    }
    pub(super) fn loader_opt(&self) -> Option<Loader> {
        Some(self.loader).filter(|l| *l != Loader::Vanilla)
    }
}

/// Identifie les jars donnés : provenance, puis Modrinth (sha1, un appel), puis CurseForge (empreinte, un appel).
pub(super) async fn identify(ctx: &Ctx<'_>, files: &[String]) -> HashMap<String, Ident> {
    let mut out: HashMap<String, Ident> = HashMap::new();
    if files.is_empty() {
        return out;
    }
    let prov = mods::read_provenance(ctx.game_dir);
    let dir = ctx.mods_dir();
    let mut sha_to_file: HashMap<String, String> = HashMap::new();
    for f in files {
        let mut id = Ident::default();
        seed_from_provenance(&mut id, prov.get(base_name(f)));
        out.insert(f.clone(), id);
        if let Ok(bytes) = std::fs::read(dir.join(f)) {
            sha_to_file.insert(crate::mojang::versions::sha1_hex(&bytes), f.clone());
        }
    }
    apply_modrinth(ctx, &mut out, &sha_to_file).await;
    // CurseForge : seulement ce que Modrinth ne connaît pas.
    if ctx.p.cf.has_key() {
        apply_curseforge(ctx, &mut out, files).await;
    }
    out
}

/// Identifiant noté à l'installation du mod (provenance).
fn seed_from_provenance(id: &mut Ident, prov: Option<&mods::Provenance>) {
    let Some(p) = prov else { return };
    match p.source.as_str() {
        "modrinth" if !p.id.is_empty() => {
            id.mr_project = Some(p.id.clone());
            id.hints.pref = Some(BrowseSource::Modrinth);
        }
        "curseforge" => {
            if let Ok(n) = p.id.parse::<u64>() {
                id.cf_mod = Some(n);
                id.hints.pref = Some(BrowseSource::Curseforge);
            }
        }
        _ => {}
    }
}

async fn apply_modrinth(ctx: &Ctx<'_>, out: &mut HashMap<String, Ident>, sha_to_file: &HashMap<String, String>) {
    let hashes: Vec<String> = sha_to_file.keys().cloned().collect();
    match ctx.p.modrinth.versions_from_hashes(&hashes).await {
        Ok(map) => {
            for (h, v) in map {
                if let Some(f) = sha_to_file.get(&h.to_ascii_lowercase()).or_else(|| sha_to_file.get(&h)) {
                    let e = out.entry(f.clone()).or_default();
                    e.mr_project = Some(v.project_id.clone());
                    let h2 = mr_hints(&v);
                    e.hints.mr_deps = h2.mr_deps;
                    e.hints.pref = Some(BrowseSource::Modrinth);
                }
            }
        }
        Err(e) => tracing::warn!("identification Modrinth impossible : {e}"),
    }
}

async fn apply_curseforge(ctx: &Ctx<'_>, out: &mut HashMap<String, Ident>, files: &[String]) {
    let dir = ctx.mods_dir();
    let mut fps: HashMap<u32, Vec<String>> = HashMap::new();
    for f in files {
        if out.get(f).is_some_and(|i| i.mr_project.is_some() && !i.hints.mr_deps.is_empty()) {
            continue;
        }
        if let Ok(bytes) = std::fs::read(dir.join(f)) {
            fps.entry(cfapi::murmur2_fingerprint(&bytes)).or_default().push(f.clone());
        }
    }
    let list: Vec<u32> = fps.keys().copied().collect();
    match ctx.p.cf.fingerprints(&list).await {
        Ok(ms) => {
            for m in ms {
                let fp = m.file.file_fingerprint as u32;
                for f in fps.get(&fp).into_iter().flatten() {
                    let e = out.entry(f.clone()).or_default();
                    e.cf_mod = Some(m.id);
                    let h = cf_hints(&m.file);
                    e.hints.cf_deps = h.cf_deps;
                    if e.hints.pref.is_none() {
                        e.hints.pref = Some(BrowseSource::Curseforge);
                    }
                }
            }
        }
        Err(e) => tracing::warn!("identification CurseForge impossible : {e}"),
    }
}
