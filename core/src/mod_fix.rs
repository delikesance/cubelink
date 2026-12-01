//! Correction automatique des problèmes de mods (Modrinth + CurseForge) : prévisualiser, appliquer, annuler.
//!
//! - `plan` n'écrit rien dans l'instance : il télécharge les candidats dans le magasin partagé et ne garde une
//!   action que si les métadonnées du jar téléchargé règlent réellement le problème.
//! - `apply` place les fichiers ; tout jar remplacé est déplacé dans `mods/.cubelink-backup/<id>/` avec un
//!   manifeste, et chaque activation / désactivation y est consignée.
//! - `undo` relit le manifeste et remet l'instance dans son état d'origine.
//!
//! Règle d'or : un pack de plusieurs centaines de mods ne doit jamais être cassé ; dans le doute, rien n'est
//! proposé (le problème passe dans `unresolved`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::browse::{self, BrowseKind, BrowseSource, Planned, ProgressCb, Providers};
use crate::mod_check::{self, DepDetail, Index, ModCheck, ModIssue};
use crate::mod_meta::{jar_meta, DepKind, JarMeta};
use crate::mods::{self, Provenance};
use crate::providers::curseforge_api::{self as cfapi, CfFile};
use crate::providers::modrinth_api::Version;
use crate::providers::modrinth_dl::{DlOptions, StoredObject};
use crate::store::index::StoreIndex;
use crate::store::link::link_into;
use crate::types::{Error, Loader, Result};
use crate::version_range::{self as vr, Flavor};

pub const BACKUP_DIR: &str = ".cubelink-backup";
/// Sauvegardes conservées par instance.
const KEEP_BACKUPS: usize = 5;
/// Versions candidates téléchargées au plus par projet.
const MAX_TRIES: usize = 3;
/// Versions essayées quand on cherche une version d'un mod qui accepte une dépendance déjà installée.
const MAX_REALIGN_TRIES: usize = 10;
/// Profondeur maximale des dépendances de dépendances.
const MAX_DEPTH: u32 = 3;
/// Nombre maximal d'actions « installer » dans un plan.
const MAX_INSTALLS: usize = 40;
/// Projets de dépendances regardés au plus pour retrouver un mod par son identifiant.
const MAX_HINTS: usize = 8;

// ---------- Contrat (sérialisé vers l'interface) ----------

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, specta::Type)]
pub struct FixAction {
    pub id: String,
    /// "install" | "update" | "enable" | "disable"
    pub kind: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// "modrinth" | "curseforge"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Jar existant concerné (mis à jour / désactivé / réactivé).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// `ModIssue.file` des problèmes que l'action règle.
    pub issue_files: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, specta::Type)]
pub struct FixUnresolved {
    pub file: String,
    pub mod_name: String,
    pub message: String,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_url: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, specta::Type)]
pub struct FixPlan {
    pub plan_id: String,
    pub actions: Vec<FixAction>,
    pub unresolved: Vec<FixUnresolved>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, specta::Type)]
pub struct FixFailure {
    pub title: String,
    pub error: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, specta::Type)]
pub struct FixResult {
    pub applied: Vec<String>,
    pub failed: Vec<FixFailure>,
    pub backup_id: Option<String>,
    pub check: ModCheck,
}

// ---------- Plan préparé (gardé en mémoire par l'application) ----------

#[derive(Clone)]
enum Op {
    /// Nom activé du jar.
    Enable(String),
    Disable(String),
    Install {
        pl: Box<Planned>,
        obj: StoredObject,
        replace: Vec<String>,
    },
}

#[derive(Clone)]
struct Step {
    action: FixAction,
    op: Op,
}

/// Plan calculé : la partie visible (`plan`) et les objets déjà téléchargés dans le magasin.
#[derive(Clone)]
pub struct PreparedFix {
    pub plan: FixPlan,
    /// Empreinte du dossier `mods` au moment du plan (voir [`mods_fingerprint`]).
    pub fingerprint: String,
    steps: Vec<Step>,
}

/// Empreinte du dossier `mods` (noms, tailles, dates des jars) : un plan n'est valable que tant qu'elle ne change pas.
pub fn mods_fingerprint(game_dir: &Path) -> String {
    use std::hash::{Hash, Hasher};
    let mut items: Vec<(String, u64, u128)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(game_dir.join("mods")) {
        for e in rd.flatten() {
            let Ok(name) = e.file_name().into_string() else { continue };
            let Ok(m) = e.metadata() else { continue };
            if !m.is_file() || name.starts_with('.') {
                continue;
            }
            let ns = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            items.push((name, m.len(), ns));
        }
    }
    items.sort();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    items.hash(&mut h);
    format!("{}-{:x}", items.len(), h.finish())
}

// ---------- Outils ----------

fn invalid(m: impl Into<String>) -> Error {
    Error::Invalid(m.into())
}

fn loader_str(l: Loader) -> &'static str {
    match l {
        Loader::Vanilla => "vanilla",
        Loader::NeoForge => "neoforge",
        Loader::Fabric => "fabric",
        Loader::Quilt => "quilt",
        Loader::Forge => "forge",
    }
}

fn source_label(s: BrowseSource) -> &'static str {
    match s {
        BrowseSource::Modrinth => "Modrinth",
        BrowseSource::Curseforge => "CurseForge",
    }
}

fn norm_slug(s: &str) -> String {
    s.trim().to_ascii_lowercase().replace('_', "-")
}

fn base_name(file: &str) -> &str {
    file.strip_suffix(".disabled").unwrap_or(file)
}

/// Mod principal d'un jar pour ce loader : (id, nom, version).
fn main_mod(meta: &JarMeta, loader: &str) -> Option<(String, String, Option<String>)> {
    let sel = mod_check::selected(meta, loader);
    let m = sel.first().copied().or_else(|| meta.mods.first())?;
    Some((m.id.clone(), m.name.clone().unwrap_or_else(|| m.id.clone()), m.version.clone()))
}

fn clean_version(v: Option<&str>) -> Option<String> {
    v.map(str::trim).filter(|v| !v.is_empty() && !v.contains('$')).map(str::to_string)
}

fn join_names(names: &[String]) -> String {
    let mut seen = Vec::new();
    for n in names {
        if !seen.contains(n) {
            seen.push(n.clone());
        }
    }
    let shown: Vec<String> = seen.iter().take(3).cloned().collect();
    let mut s = shown.join(", ");
    if seen.len() > 3 {
        s.push_str(&format!(" et {} autres", seen.len() - 3));
    }
    s
}

/// Besoins d'un remplacement : chaque id doit être fourni par le jar, avec une version dans toutes les plages.
#[derive(Clone, Default)]
struct Need {
    reqs: Vec<(String, Vec<String>, Flavor)>,
    /// Le candidat doit accepter ces dépendances telles qu'installées : `Some(v)` = sa plage doit contenir `v`,
    /// `None` = il ne doit pas l'exiger du tout.
    accept: Vec<(String, Option<String>)>,
    /// Jar que le candidat remplacerait (pour la simulation dans le pack).
    replace: Option<String>,
}

impl Need {
    fn reqs(reqs: Vec<(String, Vec<String>, Flavor)>) -> Self {
        Need { reqs, ..Default::default() }
    }
    fn tries(&self) -> usize {
        if self.accept.is_empty() {
            MAX_TRIES
        } else {
            MAX_REALIGN_TRIES
        }
    }
}

fn version_ok(ranges: &[String], flavor: Flavor, version: Option<&str>) -> bool {
    match version {
        // Version inconnue : indécidable, on ne bloque pas.
        None => true,
        Some(v) => ranges.iter().all(|r| vr::matches(r, v, flavor) != Some(false)),
    }
}

/// Versions sous lesquelles `meta` fournit `id` (mod, `provides`, jars imbriqués).
fn provided_versions(meta: &JarMeta, loader: &str, id: &str) -> Vec<Option<String>> {
    let mut out = Vec::new();
    for m in mod_check::selected(meta, loader) {
        if m.id == id {
            out.push(m.version.clone());
        }
        for (p, pv) in &m.provides {
            if p == id {
                out.push(pv.clone().or_else(|| m.version.clone()));
            }
        }
    }
    for (n, v) in &meta.nested {
        if n == id {
            out.push(v.clone());
        }
    }
    out
}

fn meta_satisfies(meta: &JarMeta, loader: &str, need: &Need) -> bool {
    need.reqs.iter().all(|(id, ranges, flavor)| {
        provided_versions(meta, loader, id).iter().any(|v| version_ok(ranges, *flavor, v.as_deref()))
    }) && meta_accepts(meta, loader, &need.accept)
}

/// Les dépendances obligatoires déclarées par le jar acceptent les versions données (`None` : ne pas l'exiger).
fn meta_accepts(meta: &JarMeta, loader: &str, accept: &[(String, Option<String>)]) -> bool {
    accept.iter().all(|(id, have)| {
        mod_check::selected(meta, loader).iter().all(|m| {
            m.deps.iter().filter(|d| d.kind == DepKind::Required && d.id == *id).all(|d| match have {
                None => false,
                Some(v) => version_ok(std::slice::from_ref(&d.range), m.flavor(), Some(v)),
            })
        })
    })
}

/// Le jar vise bien ce Minecraft et ce loader.
fn compat_ok(meta: &Arc<JarMeta>, mc: &str, loader: &str) -> bool {
    let (issues, _) = mod_check::analyze(&[("candidat.jar".to_string(), meta.clone())], mc, loader);
    !issues.iter().any(|i| i.kind == "wrong_minecraft" || i.kind == "wrong_loader")
}

// ---------- Identification ----------

#[derive(Clone, Default)]
struct Hints {
    pref: Option<BrowseSource>,
    /// (project_id, version_id) de dépendances obligatoires Modrinth.
    mr_deps: Vec<(Option<String>, Option<String>)>,
    cf_deps: Vec<u64>,
}

#[derive(Clone, Default)]
struct Ident {
    mr_project: Option<String>,
    cf_mod: Option<u64>,
    hints: Hints,
}

impl Ident {
    fn preferred(&self) -> BrowseSource {
        self.hints.pref.unwrap_or(BrowseSource::Modrinth)
    }
}

fn mr_hints(v: &Version) -> Hints {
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

fn cf_hints(f: &CfFile) -> Hints {
    Hints {
        pref: Some(BrowseSource::Curseforge),
        mr_deps: Vec::new(),
        cf_deps: f.dependencies.iter().filter(|d| d.relation_type == cfapi::REL_REQUIRED).map(|d| d.mod_id).collect(),
    }
}

struct Ctx<'a> {
    p: &'a Providers,
    mc: &'a str,
    loader: Loader,
    loader_s: &'static str,
    game_dir: &'a Path,
    store_root: &'a Path,
    index: &'a StoreIndex,
    dl: &'a DlOptions,
    /// Jars actifs du pack et erreurs de départ (fichier, message) : sert à simuler un candidat dans le pack.
    jars: &'a [(String, Arc<JarMeta>)],
    baseline: HashSet<(String, String)>,
}

impl Ctx<'_> {
    /// Le candidat, placé dans le pack (à la place de `replace`), crée-t-il un problème qui n'existait pas ?
    /// Les dépendances absentes du candidat ne comptent pas : elles sont ajoutées au plan ensuite.
    fn breaks_pack(&self, name: &str, meta: &Arc<JarMeta>, replace: Option<&str>) -> bool {
        !self.new_issues(name, meta, replace.into_iter().collect::<Vec<_>>().as_slice()).is_empty()
    }

    /// Erreurs nouvelles si `meta` (fichier `name`) entre dans le pack à la place de `replace`.
    fn new_issues(&self, name: &str, meta: &Arc<JarMeta>, replace: &[&str]) -> Vec<ModIssue> {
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

    fn mods_dir(&self) -> PathBuf {
        self.game_dir.join("mods")
    }
    fn loader_opt(&self) -> Option<Loader> {
        Some(self.loader).filter(|l| *l != Loader::Vanilla)
    }
}

/// Identifie les jars donnés : provenance, puis Modrinth (sha1, un appel), puis CurseForge (empreinte, un appel).
async fn identify(ctx: &Ctx<'_>, files: &[String]) -> HashMap<String, Ident> {
    let mut out: HashMap<String, Ident> = HashMap::new();
    if files.is_empty() {
        return out;
    }
    let prov = mods::read_provenance(ctx.game_dir);
    let dir = ctx.mods_dir();
    let mut sha_to_file: HashMap<String, String> = HashMap::new();
    for f in files {
        let mut id = Ident::default();
        if let Some(p) = prov.get(base_name(f)) {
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
        out.insert(f.clone(), id);
        if let Ok(bytes) = std::fs::read(dir.join(f)) {
            sha_to_file.insert(crate::mojang::versions::sha1_hex(&bytes), f.clone());
        }
    }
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
    // CurseForge : seulement ce que Modrinth ne connaît pas.
    if ctx.p.cf.has_key() {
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
    out
}

// ---------- Candidats ----------

#[derive(Clone)]
struct Cand {
    pl: Planned,
    version: String,
    hints: Hints,
}

struct Found {
    cand: Cand,
    obj: StoredObject,
    meta: Arc<JarMeta>,
}

enum Outcome {
    Found(Box<Found>),
    /// Fichier non distribuable (page éventuelle).
    Closed(Option<String>),
    Nothing,
}

async fn mr_cands(ctx: &Ctx<'_>, project: &str, limit: usize) -> Vec<Cand> {
    match browse::modrinth_versions(ctx.p, project, BrowseKind::Mod, Some(ctx.mc), ctx.loader_opt()).await {
        Ok(vs) => vs
            .iter()
            .filter_map(|v| {
                browse::plan_modrinth(ctx.p, v, ".jar").ok().map(|pl| Cand {
                    pl,
                    version: v.version_number.clone(),
                    hints: mr_hints(v),
                })
            })
            .take(limit)
            .collect(),
        Err(e) => {
            tracing::debug!("versions Modrinth de {project} : {e}");
            Vec::new()
        }
    }
}

/// Candidats CurseForge et présence d'un fichier non distribuable.
async fn cf_cands(ctx: &Ctx<'_>, mod_id: u64, limit: usize) -> (Vec<Cand>, bool) {
    match browse::cf_versions(ctx.p, &mod_id.to_string(), BrowseKind::Mod, Some(ctx.mc), ctx.loader_opt()).await {
        Ok(fs) => {
            let closed = fs.iter().any(|f| f.url().is_none());
            let c = fs
                .iter()
                .filter_map(|f| {
                    browse::plan_cf(ctx.p, f, mod_id, ".jar").ok().map(|pl| Cand {
                        pl,
                        version: if f.display_name.trim().is_empty() {
                            f.file_name.clone()
                        } else {
                            f.display_name.clone()
                        },
                        hints: cf_hints(f),
                    })
                })
                .take(limit)
                .collect();
            (c, closed)
        }
        Err(e) => {
            tracing::debug!("fichiers CurseForge de {mod_id} : {e}");
            (Vec::new(), false)
        }
    }
}

/// Télécharge les candidats dans le magasin (le plus récent d'abord) et garde le premier qui convient.
async fn try_cands(ctx: &Ctx<'_>, cands: Vec<Cand>, need: &Need) -> Option<Box<Found>> {
    for cand in cands {
        if browse::check_url(&cand.pl.url, cand.pl.source, ctx.p.allow_loopback).is_err()
            || need.replace.as_deref().is_some_and(|r| base_name(r) == cand.pl.name)
        {
            continue;
        }
        let obj = match browse::fetch(&cand.pl, ctx.store_root, ctx.index, ctx.dl).await {
            Ok(o) => o,
            Err(e) => {
                tracing::warn!("téléchargement de {} : {e}", cand.pl.name);
                continue;
            }
        };
        let Some(meta) = jar_meta(&ctx.store_root.join(&obj.rel_path)) else { continue };
        if !compat_ok(&meta, ctx.mc, ctx.loader_s) || !meta_satisfies(&meta, ctx.loader_s, need) {
            continue;
        }
        if need.reqs.is_empty() && mod_check::selected(&meta, ctx.loader_s).is_empty() {
            continue;
        }
        if ctx.breaks_pack(&cand.pl.name, &meta, need.replace.as_deref()) {
            tracing::debug!("{} écarté : il créerait un nouveau problème dans le pack", cand.pl.name);
            continue;
        }
        return Some(Box::new(Found { cand, obj, meta }));
    }
    None
}

async fn in_project(ctx: &Ctx<'_>, src: BrowseSource, project: &str, need: &Need) -> Outcome {
    match src {
        BrowseSource::Modrinth => {
            if browse::safe_token(project, "projet").is_err() {
                return Outcome::Nothing;
            }
            let c = mr_cands(ctx, project, need.tries()).await;
            try_cands(ctx, c, need).await.map_or(Outcome::Nothing, Outcome::Found)
        }
        BrowseSource::Curseforge => {
            let Ok(id) = project.parse::<u64>() else { return Outcome::Nothing };
            let (c, closed) = cf_cands(ctx, id, need.tries()).await;
            if let Some(f) = try_cands(ctx, c, need).await {
                return Outcome::Found(f);
            }
            if closed {
                let url = ctx
                    .p
                    .cf
                    .mod_info(id)
                    .await
                    .ok()
                    .and_then(|m| m.links.and_then(|l| l.website_url))
                    .filter(|u| u.starts_with("https://"));
                return Outcome::Closed(url);
            }
            Outcome::Nothing
        }
    }
}

/// Projets de dépendances déclarés : ceux dont le slug ressemble à `slug` d'abord, puis (sans slug trouvé) quelques autres.
async fn by_hints(ctx: &Ctx<'_>, src: BrowseSource, hints: &Hints, slug: &str, need: &Need) -> Outcome {
    let want = norm_slug(slug);
    let mut known: Vec<(String, String)> = Vec::new(); // (identifiant du projet, slug)
    match src {
        BrowseSource::Modrinth => {
            for (pid, vid) in hints.mr_deps.iter().take(MAX_HINTS) {
                let pid = match (pid, vid) {
                    (Some(p), _) => p.clone(),
                    (None, Some(v)) if browse::safe_token(v, "version").is_ok() => {
                        match ctx.p.modrinth.version(v).await {
                            Ok(v) => v.project_id,
                            Err(_) => continue,
                        }
                    }
                    _ => continue,
                };
                if browse::safe_token(&pid, "projet").is_err() {
                    continue;
                }
                let s = ctx.p.modrinth.project(&pid).await.map(|p| p.slug).unwrap_or_default();
                known.push((pid, s));
            }
        }
        BrowseSource::Curseforge => {
            for id in hints.cf_deps.iter().take(MAX_HINTS) {
                let s = ctx.p.cf.mod_info(*id).await.map(|m| m.slug).unwrap_or_default();
                known.push((id.to_string(), s));
            }
        }
    }
    let (exact, others): (Vec<_>, Vec<_>) = known.into_iter().partition(|(_, s)| norm_slug(s) == want);
    let order: Vec<String> = if exact.is_empty() {
        others.into_iter().take(4).map(|(p, _)| p).collect()
    } else {
        exact.into_iter().map(|(p, _)| p).collect()
    };
    let mut closed = None;
    for pid in order {
        match in_project(ctx, src, &pid, need).await {
            Outcome::Found(f) => return Outcome::Found(f),
            Outcome::Closed(u) => closed = Some(u),
            Outcome::Nothing => {}
        }
    }
    closed.map_or(Outcome::Nothing, Outcome::Closed)
}

/// Repli : le slug du projet est souvent l'identifiant du mod.
async fn by_slug(ctx: &Ctx<'_>, src: BrowseSource, slug: &str, need: &Need) -> Outcome {
    let want = norm_slug(slug);
    if want.is_empty() {
        return Outcome::Nothing;
    }
    match src {
        BrowseSource::Modrinth => {
            let mut tried = Vec::new();
            for s in [slug.to_string(), want.clone()] {
                if tried.contains(&s) {
                    continue;
                }
                tried.push(s.clone());
                if let Outcome::Found(f) = in_project(ctx, src, &s, need).await {
                    return Outcome::Found(f);
                }
            }
            Outcome::Nothing
        }
        BrowseSource::Curseforge => {
            if !ctx.p.cf.has_key() {
                return Outcome::Nothing;
            }
            let Ok(r) =
                ctx.p.cf.search(cfapi::CLASS_MOD, slug, Some(ctx.mc), None, cfapi::sort_field(None), 0, 5).await
            else {
                return Outcome::Nothing;
            };
            let mut closed = None;
            for hit in r.data.into_iter().filter(|m| norm_slug(&m.slug) == want) {
                match in_project(ctx, src, &hit.id.to_string(), need).await {
                    Outcome::Found(f) => return Outcome::Found(f),
                    Outcome::Closed(u) => closed = Some(u),
                    Outcome::Nothing => {}
                }
            }
            closed.map_or(Outcome::Nothing, Outcome::Closed)
        }
    }
}

fn other(s: BrowseSource) -> BrowseSource {
    match s {
        BrowseSource::Modrinth => BrowseSource::Curseforge,
        BrowseSource::Curseforge => BrowseSource::Modrinth,
    }
}

/// Dépendance absente (ou trop ancienne) : via les dépendances du mod qui la requiert, puis par slug.
async fn resolve_dependency(ctx: &Ctx<'_>, need: &Need, hints: &Hints, slug: &str) -> Outcome {
    let first = hints.pref.unwrap_or(BrowseSource::Modrinth);
    let mut closed = None;
    for src in [first, other(first)] {
        for o in [by_hints(ctx, src, hints, slug, need).await, by_slug(ctx, src, slug, need).await] {
            match o {
                Outcome::Found(f) => return Outcome::Found(f),
                Outcome::Closed(u) => closed = Some(u),
                Outcome::Nothing => {}
            }
        }
    }
    closed.map_or(Outcome::Nothing, Outcome::Closed)
}

/// Mise à jour d'un jar identifié vers la dernière version compatible de son projet (puis, à défaut, par slug).
async fn resolve_update(ctx: &Ctx<'_>, ident: &Ident, slug: &str, need: &Need) -> Outcome {
    let first = ident.preferred();
    let mut closed = None;
    for src in [first, other(first)] {
        let project = match src {
            BrowseSource::Modrinth => ident.mr_project.clone(),
            BrowseSource::Curseforge => ident.cf_mod.map(|n| n.to_string()),
        };
        let mut outs = Vec::new();
        if let Some(p) = project {
            outs.push(in_project(ctx, src, &p, need).await);
        }
        outs.push(by_slug(ctx, src, slug, need).await);
        for o in outs {
            match o {
                Outcome::Found(f) => return Outcome::Found(f),
                Outcome::Closed(u) => closed = Some(u),
                Outcome::Nothing => {}
            }
        }
    }
    closed.map_or(Outcome::Nothing, Outcome::Closed)
}

// ---------- Construction du plan ----------

#[derive(Default)]
struct State {
    steps: Vec<Step>,
    unresolved: Vec<FixUnresolved>,
    /// Ids fournis par les installations / mises à jour prévues : (id, version, index du pas).
    provided: Vec<(String, Option<String>, usize)>,
    installs: usize,
}

impl State {
    fn add_issue_files(&mut self, idx: usize, files: &[String]) {
        for f in files {
            if !self.steps[idx].action.issue_files.contains(f) {
                self.steps[idx].action.issue_files.push(f.clone());
            }
        }
    }

    /// Pas déjà prévus qui couvrent tous les besoins (alors on les réutilise).
    fn covering(&self, need: &Need) -> Option<Vec<usize>> {
        let mut out = Vec::new();
        for (id, ranges, flavor) in &need.reqs {
            let hit =
                self.provided.iter().find(|(pid, v, _)| pid == id && version_ok(ranges, *flavor, v.as_deref()))?;
            if !out.contains(&hit.2) {
                out.push(hit.2);
            }
        }
        (!out.is_empty()).then_some(out)
    }

    fn push(&mut self, mut action: FixAction, op: Op) -> usize {
        action.id = format!("a{}", self.steps.len() + 1);
        self.steps.push(Step { action, op });
        self.steps.len() - 1
    }

    fn unresolve(&mut self, file: &str, mod_name: &str, message: &str, reason: String, page_url: Option<String>) {
        let u = FixUnresolved {
            file: file.to_string(),
            mod_name: mod_name.to_string(),
            message: message.to_string(),
            reason,
            page_url,
        };
        if !self.unresolved.contains(&u) {
            self.unresolved.push(u);
        }
    }
}

fn no_version_reason(ctx: &Ctx<'_>) -> String {
    let l = browse::accepted(ctx.loader_opt()).join("/");
    format!(
        "Aucune version compatible avec Minecraft {} ({}) sur Modrinth ni CurseForge.",
        ctx.mc,
        if l.is_empty() { "tout loader" } else { &l }
    )
}

fn failure_reason(ctx: &Ctx<'_>, o: &Outcome) -> (String, Option<String>) {
    match o {
        Outcome::Closed(u) => {
            ("L'auteur interdit le téléchargement par les applications (CurseForge).".into(), u.clone())
        }
        _ => (no_version_reason(ctx), None),
    }
}

/// Enregistre une installation ou une mise à jour trouvée.
#[allow(clippy::too_many_arguments)]
fn stage_found(
    ctx: &Ctx<'_>,
    st: &mut State,
    f: &Found,
    kind: &str,
    file: Option<&str>,
    issue_files: &[String],
    detail: Option<String>,
    old_name: Option<&str>,
) -> usize {
    // Même fichier déjà prévu : on réutilise.
    if let Some(i) = st.steps.iter().position(|s| matches!(&s.op, Op::Install { pl, .. } if pl.name == f.cand.pl.name))
    {
        st.add_issue_files(i, issue_files);
        return i;
    }
    let (id, name, ver) =
        main_mod(&f.meta, ctx.loader_s).unwrap_or_else(|| (f.cand.pl.name.clone(), f.cand.pl.name.clone(), None));
    let _ = id;
    let version = clean_version(ver.as_deref()).unwrap_or_else(|| f.cand.version.clone());
    let src = source_label(f.cand.pl.source);
    let title = if kind == "update" {
        format!("Mettre à jour {} vers {version} ({src})", old_name.unwrap_or(&name))
    } else {
        format!("Installer {name} {version} ({src})")
    };
    let replace: Vec<String> = file.map(|f| vec![f.to_string()]).unwrap_or_default();
    let action = FixAction {
        id: String::new(),
        kind: kind.into(),
        title,
        detail,
        source: Some(f.cand.pl.source.as_str().to_string()),
        file: file.map(str::to_string),
        issue_files: issue_files.to_vec(),
    };
    let idx = st.push(action, Op::Install { pl: Box::new(f.cand.pl.clone()), obj: f.obj.clone(), replace });
    st.installs += 1;
    for m in mod_check::selected(&f.meta, ctx.loader_s) {
        st.provided.push((m.id.clone(), m.version.clone(), idx));
        for (p, pv) in &m.provides {
            st.provided.push((p.clone(), pv.clone().or_else(|| m.version.clone()), idx));
        }
    }
    for (n, v) in &f.meta.nested {
        st.provided.push((n.clone(), v.clone(), idx));
    }
    idx
}

/// Dépendances obligatoires du jar qu'aucun jar actif, aucune autre action ni lui-même ne fournit.
fn unmet_deps(ctx: &Ctx<'_>, st: &State, active: &Index, meta: &JarMeta) -> Vec<(String, Vec<String>, Flavor)> {
    let mixinextras_builtin = ctx.loader_s != "forge"
        && (ctx.loader_s != "neoforge" || vr::compare(ctx.mc, "1.20.4").is_some_and(|o| o != std::cmp::Ordering::Less));
    let mut out: Vec<(String, Vec<String>, Flavor)> = Vec::new();
    for m in mod_check::selected(meta, ctx.loader_s) {
        for d in &m.deps {
            if d.kind != DepKind::Required
                || d.side == "SERVER"
                || d.id == "minecraft"
                || mod_check::BUILTIN_IDS.contains(&d.id.as_str())
                || (d.id == "mixinextras" && mixinextras_builtin)
            {
                continue;
            }
            let ranges = vec![d.range.clone()];
            let flavor = m.flavor();
            let by_active = active
                .get(&d.id)
                .is_some_and(|ps| ps.iter().any(|p| version_ok(&ranges, flavor, p.version.as_deref())));
            let by_plan = st.provided.iter().any(|(id, v, _)| *id == d.id && version_ok(&ranges, flavor, v.as_deref()));
            let by_self =
                provided_versions(meta, ctx.loader_s, &d.id).iter().any(|v| version_ok(&ranges, flavor, v.as_deref()));
            if !(by_active || by_plan || by_self) && !out.iter().any(|(i, _, _)| *i == d.id) {
                out.push((d.id.clone(), ranges, flavor));
            }
        }
    }
    out
}

/// Installe les dépendances obligatoires du candidat retenu (profondeur bornée).
fn install_deps<'a>(
    ctx: &'a Ctx<'a>,
    st: &'a mut State,
    active: &'a Index,
    parent: &'a Found,
    parent_title: String,
    issue_files: Vec<String>,
    depth: u32,
) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
    Box::pin(async move {
        if depth >= MAX_DEPTH {
            return;
        }
        let deps = unmet_deps(ctx, st, active, &parent.meta);
        let pname = main_mod(&parent.meta, ctx.loader_s).map_or(parent.cand.pl.name.clone(), |m| m.1);
        for (id, ranges, flavor) in deps {
            if st.installs >= MAX_INSTALLS {
                return;
            }
            let need = Need::reqs(vec![(id.clone(), ranges, flavor)]);
            if let Some(idx) = st.covering(&need) {
                for i in idx {
                    st.add_issue_files(i, &issue_files);
                }
                continue;
            }
            match resolve_dependency(ctx, &need, &parent.cand.hints, &id).await {
                Outcome::Found(f) => {
                    stage_found(ctx, st, &f, "install", None, &issue_files, Some(format!("Requis par {pname}.")), None);
                    install_deps(ctx, st, active, &f, parent_title.clone(), issue_files.clone(), depth + 1).await;
                }
                o => {
                    let (reason, url) = failure_reason(ctx, &o);
                    let file = issue_files.first().cloned().unwrap_or_default();
                    st.unresolve(&file, &pname, &format!("Requiert {id} (absent)."), reason, url);
                }
            }
        }
    })
}

/// Un jar désactivé qui fournit les ids manquants.
fn find_disabled(ctx: &Ctx<'_>, entries: &[mods::ModEntry], need: &Need) -> Option<(String, String)> {
    let dir = ctx.mods_dir();
    for e in entries.iter().filter(|e| !e.enabled) {
        let Some(meta) = jar_meta(&dir.join(&e.file)) else { continue };
        if meta_satisfies(&meta, ctx.loader_s, need) && compat_ok(&meta, ctx.mc, ctx.loader_s) {
            let base = base_name(&e.file).to_string();
            let name = main_mod(&meta, ctx.loader_s).map_or(base.clone(), |m| m.1);
            return Some((base, name));
        }
    }
    None
}

fn requirers_text(items: &[(&ModIssue, &DepDetail)]) -> String {
    let names: Vec<String> = items.iter().map(|(i, _)| i.mod_name.clone()).collect();
    join_names(&names)
}

/// Change de version chaque mod qui exige une dépendance introuvable ou trop récente : la plus récente compatible
/// avec ce Minecraft / loader qui accepte la dépendance telle qu'installée (`have` : `None` = ne pas l'exiger).
/// Renvoie les problèmes restés sans solution.
#[allow(clippy::too_many_arguments)]
async fn realign<'i>(
    ctx: &Ctx<'_>,
    st: &mut State,
    active: &Index,
    metas: &HashMap<String, Arc<JarMeta>>,
    ident_of: &(dyn Fn(&str) -> Ident + Sync),
    items: &[(&'i ModIssue, &'i DepDetail)],
    have: &(dyn Fn(&DepDetail) -> Option<String> + Sync),
    dep_label: &str,
    replaced: &mut HashSet<String>,
) -> Vec<(&'i ModIssue, &'i DepDetail)> {
    let mut rest = Vec::new();
    for (i, d) in items.iter().copied() {
        if replaced.contains(&i.file) || st.installs >= MAX_INSTALLS {
            rest.push((i, d));
            continue;
        }
        let Some(meta) = metas.get(&i.file) else {
            rest.push((i, d));
            continue;
        };
        let Some((mid, name, old_ver)) = main_mod(meta, ctx.loader_s) else {
            rest.push((i, d));
            continue;
        };
        let have_v = have(d);
        let need = Need {
            reqs: vec![(mid.clone(), Vec::new(), d.flavor)],
            accept: vec![(d.id.clone(), have_v.clone())],
            replace: Some(i.file.clone()),
        };
        match resolve_update(ctx, &ident_of(&i.file), &mid, &need).await {
            Outcome::Found(f) => {
                let issue_files = vec![i.file.clone()];
                let detail = match &have_v {
                    Some(v) => format!("Accepte {dep_label} {} déjà installé : aucun {dep_label} plus récent n'existe pour Minecraft {}.", clean_version(Some(v)).unwrap_or_else(|| v.clone()), ctx.mc),
                    None => format!("N'a plus besoin de {dep_label}, introuvable pour Minecraft {}.", ctx.mc),
                };
                let idx = stage_found(ctx, st, &f, "update", Some(&i.file), &issue_files, Some(detail), Some(&name));
                let new_ver = main_mod(&f.meta, ctx.loader_s)
                    .and_then(|m| clean_version(m.2.as_deref()))
                    .unwrap_or_else(|| f.cand.version.clone());
                let older = old_ver.as_deref().and_then(|o| vr::compare(&new_ver, o)) == Some(std::cmp::Ordering::Less);
                if older {
                    st.steps[idx].action.title =
                        format!("Revenir à {name} {new_ver} ({})", source_label(f.cand.pl.source));
                }
                replaced.insert(i.file.clone());
                install_deps(ctx, st, active, &f, name.clone(), issue_files, 0).await;
            }
            _ => rest.push((i, d)),
        }
    }
    rest
}

/// Calcule le plan de correction. N'écrit rien dans `game_dir` (les candidats vont dans le magasin).
#[allow(clippy::too_many_arguments)]
pub async fn plan(
    p: &Providers,
    mc: &str,
    loader: Loader,
    game_dir: &Path,
    store_root: &Path,
    index: &StoreIndex,
    dl: &DlOptions,
    progress: ProgressCb<'_>,
) -> Result<PreparedFix> {
    let fingerprint = mods_fingerprint(game_dir);
    let det = mod_check::check_detailed(game_dir, mc, loader_str(loader))?;
    let baseline = det
        .check
        .issues
        .iter()
        .filter(|i| i.severity == "error")
        .map(|i| (i.file.clone(), i.message.clone()))
        .collect();
    let ctx =
        Ctx { p, mc, loader, loader_s: loader_str(loader), game_dir, store_root, index, dl, jars: &det.jars, baseline };
    let metas: HashMap<String, Arc<JarMeta>> = det.jars.iter().cloned().collect();
    let active: Index = mod_check::build_index(&det.jars);
    let entries = mods::list(game_dir)?;
    let mut st = State::default();

    let errors: Vec<&ModIssue> = det.check.issues.iter().filter(|i| i.severity == "error").collect();
    let mut dups: BTreeMap<String, Vec<&ModIssue>> = BTreeMap::new();
    let mut wrongs: BTreeMap<String, Vec<&ModIssue>> = BTreeMap::new();
    let mut absent: BTreeMap<String, Vec<(&ModIssue, &DepDetail)>> = BTreeMap::new();
    let mut outdated: BTreeMap<String, Vec<(&ModIssue, &DepDetail)>> = BTreeMap::new();
    for i in &errors {
        match i.kind.as_str() {
            "incompatible" => st.unresolve(
                &i.file,
                &i.mod_name,
                &i.message,
                "Incompatibilité : choisis toi-même le mod à désactiver.".into(),
                None,
            ),
            "duplicate" => dups.entry(i.related.clone().unwrap_or_default()).or_default().push(i),
            "wrong_minecraft" | "wrong_loader" => wrongs.entry(i.file.clone()).or_default().push(i),
            "missing_dep" => match det.details.get(&(i.file.clone(), i.message.clone())) {
                Some(d) => match &d.provider {
                    None => absent.entry(d.id.clone()).or_default().push((i, d)),
                    Some(pf) => outdated.entry(pf.clone()).or_default().push((i, d)),
                },
                None => st.unresolve(
                    &i.file,
                    &i.mod_name,
                    &i.message,
                    "Problème non corrigeable automatiquement.".into(),
                    None,
                ),
            },
            _ => {
                st.unresolve(&i.file, &i.mod_name, &i.message, "Problème non corrigeable automatiquement.".into(), None)
            }
        }
    }
    let total = (dups.len() + wrongs.len() + absent.len() + outdated.len()) as u32 + 1;
    let done = std::sync::atomic::AtomicU32::new(0);
    let tick = |label: &str| {
        let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        progress(n, total, label);
    };
    progress(0, total, "Analyse des mods");

    // 1) Doublons : désactiver les exemplaires les plus anciens, sans réseau.
    let mut disabled: HashSet<String> = HashSet::new();
    for (reference, issues) in &dups {
        let mut members: Vec<String> = vec![reference.clone()];
        members.extend(issues.iter().map(|i| i.file.clone()));
        members.dedup();
        let ver = |f: &str| metas.get(f).and_then(|m| main_mod(m, ctx.loader_s)).and_then(|m| m.2);
        let mut best = reference.clone();
        let mut decided = false;
        for f in &members {
            if let (Some(a), Some(b)) = (ver(f), ver(&best)) {
                match vr::compare(&a, &b) {
                    Some(std::cmp::Ordering::Greater) => {
                        best = f.clone();
                        decided = true;
                    }
                    Some(std::cmp::Ordering::Less) => decided = true,
                    _ => {}
                }
            }
        }
        let issue_files: Vec<String> = issues.iter().map(|i| i.file.clone()).collect();
        for f in members.iter().filter(|f| **f != best) {
            let name = issues
                .iter()
                .find(|i| i.file == *f)
                .map(|i| i.mod_name.clone())
                .or_else(|| metas.get(f).and_then(|m| main_mod(m, ctx.loader_s)).map(|m| m.1))
                .unwrap_or_else(|| f.clone());
            let title = if decided {
                format!("Désactiver l'ancien exemplaire de {name}")
            } else {
                format!("Désactiver le doublon de {name}")
            };
            let action = FixAction {
                id: String::new(),
                kind: "disable".into(),
                title,
                detail: Some(format!("Garde {best}.")),
                source: None,
                file: Some(f.clone()),
                issue_files: issue_files.clone(),
            };
            st.push(action, Op::Disable(f.clone()));
            disabled.insert(f.clone());
        }
        tick("Doublons");
    }

    // 2) Dépendances absentes : réactiver d'abord un jar désactivé qui les fournit (hors ligne).
    let mut net_absent: Vec<(String, Vec<(&ModIssue, &DepDetail)>)> = Vec::new();
    for (id, items) in absent {
        let items: Vec<(&ModIssue, &DepDetail)> =
            items.into_iter().filter(|(i, _)| !disabled.contains(&i.file)).collect();
        if items.is_empty() {
            continue;
        }
        let need =
            Need::reqs(vec![(id.clone(), items.iter().map(|(_, d)| d.range.clone()).collect(), items[0].1.flavor)]);
        let issue_files: Vec<String> = items.iter().map(|(i, _)| i.file.clone()).collect();
        if let Some((base, name)) = find_disabled(&ctx, &entries, &need) {
            if let Some(i) = st.steps.iter().position(|s| matches!(&s.op, Op::Enable(f) if *f == base)) {
                st.add_issue_files(i, &issue_files);
            } else {
                let action = FixAction {
                    id: String::new(),
                    kind: "enable".into(),
                    title: format!("Réactiver {name}"),
                    detail: Some(format!("Requis par {}.", requirers_text(&items))),
                    source: None,
                    file: Some(base.clone()),
                    issue_files,
                };
                st.push(action, Op::Enable(base));
            }
            tick("Réactivation");
        } else {
            net_absent.push((id, items));
        }
    }

    // 3) Identification (un seul lot Modrinth, un seul lot CurseForge) des jars concernés.
    let mut to_identify: Vec<String> = Vec::new();
    for f in wrongs.keys() {
        to_identify.push(f.clone());
    }
    for (pf, items) in &outdated {
        if items.iter().any(|(i, _)| !disabled.contains(&i.file)) {
            to_identify.push(pf.clone());
            to_identify.extend(items.iter().map(|(i, _)| i.file.clone()));
        }
    }
    for (_, items) in &net_absent {
        for (i, _) in items {
            to_identify.push(i.file.clone());
        }
    }
    to_identify.sort();
    to_identify.dedup();
    to_identify.retain(|f| metas.contains_key(f));
    progress(done.load(std::sync::atomic::Ordering::Relaxed), total, "Identification des mods concernés");
    let idents = identify(&ctx, &to_identify).await;
    let ident_of = |f: &str| idents.get(f).cloned().unwrap_or_default();

    // 4) Mauvais Minecraft / loader : mise à jour du jar.
    let mut replaced: HashSet<String> = HashSet::new();
    for (file, issues) in &wrongs {
        let Some(meta) = metas.get(file) else { continue };
        let (mid, name, _) = main_mod(meta, ctx.loader_s).unwrap_or_else(|| (file.clone(), file.clone(), None));
        progress(done.load(std::sync::atomic::Ordering::Relaxed), total, &format!("Recherche d'une version de {name}"));
        let o =
            resolve_update(&ctx, &ident_of(file), &mid, &Need { replace: Some(file.clone()), ..Default::default() })
                .await;
        match o {
            Outcome::Found(f) => {
                let issue_files = vec![file.clone()];
                stage_found(
                    &ctx,
                    &mut st,
                    &f,
                    "update",
                    Some(file),
                    &issue_files,
                    Some(issues[0].message.clone()),
                    Some(&name),
                );
                replaced.insert(file.clone());
                install_deps(&ctx, &mut st, &active, &f, name.clone(), issue_files, 0).await;
            }
            o => {
                let (reason, url) = failure_reason(&ctx, &o);
                for i in issues {
                    st.unresolve(&i.file, &i.mod_name, &i.message, reason.clone(), url.clone());
                }
            }
        }
        tick(&name);
    }

    // 5) Fournisseur trop ancien : mise à jour du fournisseur.
    for (provider, items) in &outdated {
        let items: Vec<(&ModIssue, &DepDetail)> =
            items.iter().copied().filter(|(i, _)| !disabled.contains(&i.file) && !replaced.contains(&i.file)).collect();
        if items.is_empty() {
            continue;
        }
        let mut reqs: Vec<(String, Vec<String>, Flavor)> = Vec::new();
        for (_, d) in &items {
            match reqs.iter_mut().find(|r| r.0 == d.id) {
                Some(r) => r.1.push(d.range.clone()),
                None => reqs.push((d.id.clone(), vec![d.range.clone()], d.flavor)),
            }
        }
        let need = Need { reqs, replace: Some(provider.clone()), ..Default::default() };
        let issue_files: Vec<String> = items.iter().map(|(i, _)| i.file.clone()).collect();
        if let Some(idx) = st.covering(&need) {
            for i in idx {
                st.add_issue_files(i, &issue_files);
            }
            continue;
        }
        let Some(meta) = metas.get(provider) else {
            continue;
        };
        let (mid, name, _) = main_mod(meta, ctx.loader_s).unwrap_or_else(|| (provider.clone(), provider.clone(), None));
        progress(done.load(std::sync::atomic::Ordering::Relaxed), total, &format!("Recherche d'une version de {name}"));
        let o = resolve_update(&ctx, &ident_of(provider), &mid, &need).await;
        match o {
            Outcome::Found(f) => {
                let detail = format!("Requis par {}.", requirers_text(&items));
                stage_found(&ctx, &mut st, &f, "update", Some(provider), &issue_files, Some(detail), Some(&name));
                replaced.insert(provider.clone());
                install_deps(&ctx, &mut st, &active, &f, name.clone(), issue_files, 0).await;
            }
            o => {
                // Pas de version du fournisseur qui convienne : on prend l'autre côté, une version de chaque mod
                // qui l'exige qui accepte le fournisseur installé.
                let have = |d: &DepDetail| provided_versions(meta, ctx.loader_s, &d.id).into_iter().flatten().next();
                let rest =
                    realign(&ctx, &mut st, &active, &metas, &ident_of, &items, &have, &name, &mut replaced).await;
                let (reason, url) = failure_reason(&ctx, &o);
                for (i, _) in rest {
                    st.unresolve(&i.file, &i.mod_name, &i.message, reason.clone(), url.clone());
                }
            }
        }
        tick(&name);
    }

    // 6) Dépendances absentes : installation.
    for (id, items) in net_absent {
        let items: Vec<(&ModIssue, &DepDetail)> =
            items.into_iter().filter(|(i, _)| !disabled.contains(&i.file) && !replaced.contains(&i.file)).collect();
        if items.is_empty() {
            continue;
        }
        let need =
            Need::reqs(vec![(id.clone(), items.iter().map(|(_, d)| d.range.clone()).collect(), items[0].1.flavor)]);
        let issue_files: Vec<String> = items.iter().map(|(i, _)| i.file.clone()).collect();
        if let Some(idx) = st.covering(&need) {
            for i in idx {
                st.add_issue_files(i, &issue_files);
            }
            continue;
        }
        if st.installs >= MAX_INSTALLS {
            for (i, _) in &items {
                st.unresolve(
                    &i.file,
                    &i.mod_name,
                    &i.message,
                    "Trop de fichiers à installer en une fois : relance la correction ensuite.".into(),
                    None,
                );
            }
            continue;
        }
        let mut hints = Hints::default();
        for (i, _) in &items {
            let h = ident_of(&i.file).hints;
            hints.pref = hints.pref.or(h.pref);
            hints.mr_deps.extend(h.mr_deps);
            hints.cf_deps.extend(h.cf_deps);
        }
        progress(done.load(std::sync::atomic::Ordering::Relaxed), total, &format!("Recherche de {id}"));
        let o = resolve_dependency(&ctx, &need, &hints, &id).await;
        match o {
            Outcome::Found(f) => {
                let detail = format!("Requis par {}.", requirers_text(&items));
                stage_found(&ctx, &mut st, &f, "install", None, &issue_files, Some(detail), None);
                install_deps(&ctx, &mut st, &active, &f, id.clone(), issue_files, 0).await;
            }
            o => {
                let rest = realign(
                    &ctx,
                    &mut st,
                    &active,
                    &metas,
                    &ident_of,
                    &items,
                    &|_: &DepDetail| None,
                    &id,
                    &mut replaced,
                )
                .await;
                let (reason, url) = failure_reason(&ctx, &o);
                for (i, _) in rest {
                    st.unresolve(&i.file, &i.mod_name, &i.message, reason.clone(), url.clone());
                }
            }
        }
        tick(&id);
    }
    progress(total, total, "Terminé");

    // Ordre d'application : activer / désactiver d'abord, puis installer / mettre à jour (les identifiants restent stables).
    let steps = st.steps;
    let actions: Vec<FixAction> = steps.iter().map(|s| s.action.clone()).collect();
    Ok(PreparedFix { plan: FixPlan { plan_id: String::new(), actions, unresolved: st.unresolved }, fingerprint, steps })
}

// ---------- Compatibilité d'un contenu avant installation (fiche Parcourir) ----------

/// Verdict pour une version d'un projet dans une instance.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, specta::Type)]
pub struct VersionVerdict {
    pub version_id: String,
    pub ok: bool,
    /// Problèmes que cette version créerait (« Iris : Requiert Sodium 0.9.x… »).
    pub problems: Vec<String>,
}

/// Résultat de [`check_content`].
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, specta::Type)]
pub struct ContentCheck {
    /// Fichiers de l'instance qui sont déjà ce projet (nom activé, même s'ils sont désactivés).
    pub installed: Vec<String>,
    /// Version la plus récente qui n'ajoute aucun problème au pack.
    pub recommended: Option<String>,
    pub verdicts: Vec<VersionVerdict>,
    /// Mods déjà présents qui empêchent toute version testée (noms affichables).
    pub blockers: Vec<String>,
}

/// Versions essayées pour trouver la version recommandée.
const CONTENT_TRIES: usize = 8;

/// Essaie les versions d'un mod dans le pack (simulation, rien n'est écrit dans l'instance) : version recommandée,
/// verdict par version, fichiers déjà installés. `only` : ne juger que cette version.
#[allow(clippy::too_many_arguments)]
pub async fn check_content(
    p: &Providers,
    mc: &str,
    loader: Loader,
    game_dir: &Path,
    store_root: &Path,
    index: &StoreIndex,
    dl: &DlOptions,
    source: BrowseSource,
    project: &str,
    only: Option<&str>,
) -> Result<ContentCheck> {
    let det = mod_check::check_detailed(game_dir, mc, loader_str(loader))?;
    let baseline = det
        .check
        .issues
        .iter()
        .filter(|i| i.severity == "error")
        .map(|i| (i.file.clone(), i.message.clone()))
        .collect();
    let ctx =
        Ctx { p, mc, loader, loader_s: loader_str(loader), game_dir, store_root, index, dl, jars: &det.jars, baseline };
    let entries = mods::list(game_dir)?;
    let mut out = ContentCheck::default();

    // Déjà installé d'après la provenance.
    for (file, pr) in mods::read_provenance(game_dir) {
        if pr.source == source.as_str()
            && pr.id == project
            && entries.iter().any(|e| base_name(&e.file) == file)
            && !out.installed.contains(&file)
        {
            out.installed.push(file);
        }
    }

    // Versions compatibles Minecraft / loader, la plus récente d'abord : (id de version, candidat ou raison).
    let mut cands: Vec<(String, std::result::Result<Cand, String>)> = Vec::new();
    match source {
        BrowseSource::Modrinth => {
            for v in browse::modrinth_versions(p, project, BrowseKind::Mod, Some(mc), ctx.loader_opt()).await? {
                let c = browse::plan_modrinth(p, &v, ".jar")
                    .map(|pl| Cand { pl, version: v.version_number.clone(), hints: mr_hints(&v) })
                    .map_err(|e| e.to_string());
                cands.push((v.id.clone(), c));
            }
        }
        BrowseSource::Curseforge => {
            let id: u64 = project.parse().map_err(|_| invalid("identifiant CurseForge invalide"))?;
            for f in browse::cf_versions(p, project, BrowseKind::Mod, Some(mc), ctx.loader_opt()).await? {
                let c = browse::plan_cf(p, &f, id, ".jar")
                    .map(|pl| Cand { pl, version: f.display_name.clone(), hints: cf_hints(&f) })
                    .map_err(|_| "L'auteur interdit le téléchargement par les applications.".to_string());
                cands.push((f.id.to_string(), c));
            }
        }
    }
    if let Some(o) = only {
        cands.retain(|(id, _)| id == o);
    }

    let dir = ctx.mods_dir();
    let mut first_problems: Option<Vec<ModIssue>> = None;
    for (vid, cand) in cands.into_iter().take(if only.is_some() { 1 } else { CONTENT_TRIES }) {
        let cand = match cand {
            Ok(c) => c,
            Err(reason) => {
                out.verdicts.push(VersionVerdict { version_id: vid, ok: false, problems: vec![reason] });
                continue;
            }
        };
        if browse::check_url(&cand.pl.url, cand.pl.source, p.allow_loopback).is_err() {
            continue;
        }
        let obj = match browse::fetch(&cand.pl, store_root, index, dl).await {
            Ok(o) => o,
            Err(e) => {
                out.verdicts.push(VersionVerdict {
                    version_id: vid,
                    ok: false,
                    problems: vec![format!("Téléchargement impossible : {e}")],
                });
                continue;
            }
        };
        let Some(meta) = jar_meta(&store_root.join(&obj.rel_path)) else { continue };
        // Le même mod déjà présent (activé ou non) : il serait remplacé, donc on le retire de la simulation.
        let mut same: Vec<String> = Vec::new();
        for e in same_mod_files(&entries, &dir, &det.jars, &meta, ctx.loader_s) {
            let b = base_name(&e).to_string();
            if !same.contains(&b) {
                same.push(b);
            }
        }
        for f in &same {
            if !out.installed.contains(f) {
                out.installed.push(f.clone());
            }
        }
        let replace: Vec<&str> = same.iter().map(String::as_str).collect();
        let issues = ctx.new_issues(&cand.pl.name, &meta, &replace);
        let ok = issues.is_empty();
        out.verdicts.push(VersionVerdict {
            version_id: vid.clone(),
            ok,
            problems: issues.iter().map(|i| format!("{} : {}", i.mod_name, i.message)).collect(),
        });
        if ok {
            out.recommended = Some(vid);
            break;
        }
        if first_problems.is_none() {
            first_problems = Some(issues);
        }
    }
    if out.recommended.is_none() {
        // Ce qui bloque toutes les versions essayées (d'après la plus récente).
        for i in first_problems.unwrap_or_default() {
            let label = format!("{} : {}", i.mod_name, i.message);
            if !out.blockers.contains(&label) {
                out.blockers.push(label);
            }
        }
    }
    Ok(out)
}

// ---------- Sauvegarde, application, annulation ----------

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
struct Manifest {
    id: String,
    /// Fichiers déplacés dans la sauvegarde (nom tel qu'il était dans `mods/`) et leur provenance.
    moved: Vec<Moved>,
    /// Fichiers ajoutés dans `mods/`.
    added: Vec<Added>,
    /// Activations / désactivations (nom activé, état d'origine).
    toggled: Vec<Toggled>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct Moved {
    file: String,
    #[serde(default)]
    provenance: Option<Provenance>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct Added {
    file: String,
    sha256: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct Toggled {
    file: String,
    was_enabled: bool,
}

impl Manifest {
    fn is_empty(&self) -> bool {
        self.moved.is_empty() && self.added.is_empty() && self.toggled.is_empty()
    }
}

fn backup_root(game_dir: &Path) -> PathBuf {
    game_dir.join("mods").join(BACKUP_DIR)
}

fn valid_backup_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Fichiers de `mods/` (activés ou non, noms réels avec `.disabled` s'il y a lieu) qui sont le même mod que `new_meta` :
/// le mod principal du fichier existant a un id fourni par le nouveau jar. Source unique du critère : la simulation
/// ([`check_content`]) et l'installation ([`same_mod_in_instance`]) ne peuvent pas diverger. `cached` : métadonnées déjà
/// lues des jars activés (sinon relues sur le disque). Un jar illisible n'est jamais compté : dans le doute, on garde.
fn same_mod_files(
    entries: &[mods::ModEntry],
    mods_dir: &Path,
    cached: &[(String, Arc<JarMeta>)],
    new_meta: &JarMeta,
    loader: &str,
) -> Vec<String> {
    let ids: HashSet<String> = mod_check::selected(new_meta, loader).iter().map(|m| m.id.clone()).collect();
    if ids.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for e in entries {
        let hit = if e.enabled { cached.iter().find(|(f, _)| *f == e.file).map(|(_, m)| m.clone()) } else { None };
        let m = hit.or_else(|| jar_meta(&mods_dir.join(&e.file)));
        if m.is_some_and(|m| main_mod(&m, loader).is_some_and(|(id, _, _)| ids.contains(&id))) {
            out.push(e.file.clone());
        }
    }
    out
}

/// Jars déjà dans `mods/` qui sont le même mod que `new_jar` (quel que soit leur nom ou leur provenance), hors `exclude`
/// (noms réels). Vide si `new_jar` est illisible.
pub(crate) fn same_mod_in_instance(
    game_dir: &Path,
    loader: Loader,
    new_jar: &Path,
    exclude: &[&str],
) -> Result<Vec<String>> {
    let Some(meta) = jar_meta(new_jar) else { return Ok(Vec::new()) };
    let entries = mods::list(game_dir)?;
    let mut v = same_mod_files(&entries, &game_dir.join("mods"), &[], &meta, loader_str(loader));
    v.retain(|f| !exclude.contains(&f.as_str()));
    Ok(v)
}

/// Sauvegarde ouverte par [`backup_replaced`] : les jars remplacés par une installation depuis le catalogue.
pub(crate) struct ReplacedBackup {
    bdir: PathBuf,
    mf: Manifest,
}

impl ReplacedBackup {
    /// L'installation a échoué : remet les jars à leur place (avec leur provenance) et supprime la sauvegarde.
    pub(crate) fn rollback(self, game_dir: &Path) {
        for m in self.mf.moved.iter().rev() {
            let _ = restore_moved(game_dir, &self.bdir, m);
        }
        let _ = std::fs::remove_dir_all(&self.bdir);
    }

    /// L'installation a réussi : consigne le fichier ajouté (pour l'annulation) et garde la sauvegarde.
    pub(crate) fn commit(mut self, game_dir: &Path, added_file: &str, sha256: &str) {
        self.mf.added.push(Added { file: added_file.to_string(), sha256: sha256.to_string() });
        if let Err(e) = write_manifest(&self.bdir, &self.mf) {
            tracing::warn!("manifeste de sauvegarde non mis à jour : {e}");
        }
        prune_backups(game_dir);
    }

    /// Noms (réels) des jars sauvegardés.
    pub(crate) fn files(&self) -> Vec<String> {
        self.mf.moved.iter().map(|m| m.file.clone()).collect()
    }
}

/// Déplace `files` (noms réels dans `mods/`) dans `mods/.cubelink-backup/<id>/` et oublie leur provenance, comme
/// [`apply`] : la sauvegarde reste annulable avec [`undo`]. Tout ou rien : en cas d'échec, ce qui a été déplacé revient.
/// `Ok(None)` si rien n'a été déplacé.
pub(crate) fn backup_replaced(game_dir: &Path, files: &[String]) -> Result<Option<ReplacedBackup>> {
    let id = new_backup_id();
    let bdir = backup_root(game_dir).join(&id);
    let mut mf = Manifest { id, ..Default::default() };
    for f in files {
        match move_to_backup(game_dir, &bdir, f) {
            Ok(Some(m)) => mf.moved.push(m),
            Ok(None) => {}
            Err(e) => {
                ReplacedBackup { bdir, mf }.rollback(game_dir);
                return Err(e);
            }
        }
    }
    if mf.is_empty() {
        let _ = std::fs::remove_dir_all(&bdir);
        return Ok(None);
    }
    // Manifeste écrit tout de suite : même si le processus s'arrête avant la fin, la sauvegarde est restaurable.
    if let Err(e) = write_manifest(&bdir, &mf) {
        ReplacedBackup { bdir, mf }.rollback(game_dir);
        return Err(e);
    }
    Ok(Some(ReplacedBackup { bdir, mf }))
}

fn new_backup_id() -> String {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    format!("{ms:015}-{:03}", N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % 1000)
}

fn write_manifest(dir: &Path, m: &Manifest) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let json = serde_json::to_vec_pretty(m).map_err(|e| Error::Other(e.to_string()))?;
    let tmp = dir.join("manifest.json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, dir.join("manifest.json"))?;
    Ok(())
}

fn prune_backups(game_dir: &Path) {
    let Ok(rd) = std::fs::read_dir(backup_root(game_dir)) else { return };
    let mut dirs: Vec<String> =
        rd.flatten().filter(|e| e.path().is_dir()).filter_map(|e| e.file_name().into_string().ok()).collect();
    dirs.sort();
    while dirs.len() > KEEP_BACKUPS {
        let old = dirs.remove(0);
        let _ = std::fs::remove_dir_all(backup_root(game_dir).join(old));
    }
}

/// Déplace `mods/<file>` dans la sauvegarde et oublie sa provenance. `Ok(None)` si le fichier n'existe pas.
fn move_to_backup(game_dir: &Path, bdir: &Path, file: &str) -> Result<Option<Moved>> {
    mods::validate_file_name(file)?;
    let src = game_dir.join("mods").join(file);
    if !src.is_file() {
        return Ok(None);
    }
    let prov = mods::read_provenance(game_dir).get(base_name(file)).cloned();
    std::fs::create_dir_all(bdir)?;
    let dst = bdir.join(file);
    if dst.exists() {
        return Err(invalid(format!("la sauvegarde contient déjà {file}")));
    }
    std::fs::rename(&src, &dst)?;
    mods::forget_provenance(game_dir, &[file.to_string()])?;
    Ok(Some(Moved { file: file.to_string(), provenance: prov }))
}

fn restore_moved(game_dir: &Path, bdir: &Path, m: &Moved) -> Result<()> {
    let dst = game_dir.join("mods").join(&m.file);
    if dst.exists() {
        return Err(invalid(format!("{} existe déjà", m.file)));
    }
    std::fs::rename(bdir.join(&m.file), &dst)?;
    if let Some(p) = &m.provenance {
        mods::record_provenance(game_dir, &[(base_name(&m.file).to_string(), p.clone())])?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn do_install(
    game_dir: &Path,
    store_root: &Path,
    index: &StoreIndex,
    bdir: &Path,
    mf: &mut Manifest,
    pl: &Planned,
    obj: &StoredObject,
    replace: &[String],
) -> Result<()> {
    mods::validate_file_name(&pl.name)?;
    std::fs::create_dir_all(game_dir.join("mods"))?;
    let mut targets: Vec<String> = replace.to_vec();
    for n in [pl.name.clone(), format!("{}.disabled", pl.name)] {
        if !targets.contains(&n) {
            targets.push(n);
        }
    }
    let mut moved_now: Vec<Moved> = Vec::new();
    let rollback = |moved: &[Moved]| {
        for m in moved.iter().rev() {
            let _ = restore_moved(game_dir, bdir, m);
        }
    };
    for t in &targets {
        match move_to_backup(game_dir, bdir, t) {
            Ok(Some(m)) => moved_now.push(m),
            Ok(None) => {}
            Err(e) => {
                rollback(&moved_now);
                return Err(e);
            }
        }
    }
    if let Err(e) = link_into(game_dir, &format!("mods/{}", pl.name), &store_root.join(&obj.rel_path)) {
        rollback(&moved_now);
        return Err(e);
    }
    index.add_ref(&obj.sha256)?;
    mods::record_provenance(
        game_dir,
        &[(pl.name.clone(), Provenance { source: pl.source.as_str().into(), id: pl.project_id.clone() })],
    )?;
    mf.moved.extend(moved_now);
    mf.added.push(Added { file: pl.name.clone(), sha256: obj.sha256.clone() });
    Ok(())
}

/// Applique les actions choisies (ordre : activer / désactiver, puis installer / mettre à jour).
/// Une action en échec n'arrête pas les autres. Renvoie `backup_id = None` si rien n'a été modifié.
#[allow(clippy::too_many_arguments)]
pub fn apply(
    prep: &PreparedFix,
    action_ids: &[String],
    game_dir: &Path,
    store_root: &Path,
    index: &StoreIndex,
    minecraft: &str,
    loader: Loader,
    progress: ProgressCb<'_>,
) -> Result<FixResult> {
    let chosen: Vec<&Step> = prep.steps.iter().filter(|s| action_ids.contains(&s.action.id)).collect();
    let ordered: Vec<&Step> = chosen
        .iter()
        .copied()
        .filter(|s| !matches!(s.op, Op::Install { .. }))
        .chain(chosen.iter().copied().filter(|s| matches!(s.op, Op::Install { .. })))
        .collect();
    let id = new_backup_id();
    let bdir = backup_root(game_dir).join(&id);
    let mut mf = Manifest { id: id.clone(), ..Default::default() };
    let (mut applied, mut failed) = (Vec::new(), Vec::new());
    let total = ordered.len() as u32;
    progress(0, total, "Application des correctifs");
    for (n, s) in ordered.iter().enumerate() {
        let r: Result<()> = match &s.op {
            Op::Enable(f) | Op::Disable(f) => {
                let enable = matches!(s.op, Op::Enable(_));
                mods::validate_file_name(f).and_then(|_| mods::toggle(game_dir, f, enable)).map(|_| {
                    mf.toggled.push(Toggled { file: f.clone(), was_enabled: !enable });
                })
            }
            Op::Install { pl, obj, replace } => {
                do_install(game_dir, store_root, index, &bdir, &mut mf, pl, obj, replace)
            }
        };
        match r {
            Ok(()) => applied.push(s.action.title.clone()),
            Err(e) => failed.push(FixFailure { title: s.action.title.clone(), error: e.to_string() }),
        }
        if !mf.is_empty() {
            let _ = write_manifest(&bdir, &mf);
        }
        progress(n as u32 + 1, total, &s.action.title);
    }
    let backup_id = if mf.is_empty() {
        let _ = std::fs::remove_dir_all(&bdir);
        None
    } else {
        write_manifest(&bdir, &mf)?;
        prune_backups(game_dir);
        Some(id)
    };
    let check = mod_check::check(game_dir, minecraft, loader_str(loader))?;
    Ok(FixResult { applied, failed, backup_id, check })
}

/// Annule une correction : retire les fichiers ajoutés, remet les fichiers déplacés, défait les activations.
pub fn undo(game_dir: &Path, backup_id: &str, index: &StoreIndex, minecraft: &str, loader: Loader) -> Result<ModCheck> {
    if !valid_backup_id(backup_id) {
        return Err(invalid("identifiant de sauvegarde invalide"));
    }
    let bdir = backup_root(game_dir).join(backup_id);
    let raw = std::fs::read(bdir.join("manifest.json"))
        .map_err(|_| Error::NotFound("sauvegarde introuvable (déjà annulée ou supprimée)".into()))?;
    let mf: Manifest = serde_json::from_slice(&raw).map_err(|e| invalid(format!("sauvegarde illisible : {e}")))?;
    let mut errors: Vec<String> = Vec::new();
    for a in mf.added.iter().rev() {
        match mods::remove(game_dir, &a.file) {
            Ok(()) => {
                let _ = index.release_ref(&a.sha256);
            }
            Err(Error::NotFound(_)) => {}
            Err(e) => errors.push(e.to_string()),
        }
    }
    for m in mf.moved.iter().rev() {
        if let Err(e) = restore_moved(game_dir, &bdir, m) {
            errors.push(format!("{} : {e}", m.file));
        }
    }
    for t in mf.toggled.iter().rev() {
        if let Err(e) = mods::toggle(game_dir, &t.file, t.was_enabled) {
            errors.push(format!("{} : {e}", t.file));
        }
    }
    if errors.is_empty() {
        let _ = std::fs::remove_dir_all(&bdir);
    } else {
        return Err(Error::Other(format!(
            "annulation incomplète ({}) ; la sauvegarde est conservée dans mods/{BACKUP_DIR}/{backup_id}",
            errors.join(" ; ")
        )));
    }
    mod_check::check(game_dir, minecraft, loader_str(loader))
}

#[cfg(test)]
mod tests;
