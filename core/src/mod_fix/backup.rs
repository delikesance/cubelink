//! Sauvegarde et manifeste : déplacer les jars remplacés, les restaurer.

use super::names::{base_name, invalid, loader_str, main_mod};
use super::*;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub(super) struct Manifest {
    pub(super) id: String,
    /// Fichiers déplacés dans la sauvegarde (nom tel qu'il était dans `mods/`) et leur provenance.
    pub(super) moved: Vec<Moved>,
    /// Fichiers ajoutés dans `mods/`.
    pub(super) added: Vec<Added>,
    /// Activations / désactivations (nom activé, état d'origine).
    pub(super) toggled: Vec<Toggled>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub(super) struct Moved {
    pub(super) file: String,
    #[serde(default)]
    pub(super) provenance: Option<Provenance>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub(super) struct Added {
    pub(super) file: String,
    pub(super) sha256: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub(super) struct Toggled {
    pub(super) file: String,
    pub(super) was_enabled: bool,
}

impl Manifest {
    pub(super) fn is_empty(&self) -> bool {
        self.moved.is_empty() && self.added.is_empty() && self.toggled.is_empty()
    }
}

pub(super) fn backup_root(game_dir: &Path) -> PathBuf {
    game_dir.join("mods").join(BACKUP_DIR)
}

pub(super) fn valid_backup_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Fichiers de `mods/` (activés ou non, noms réels avec `.disabled` s'il y a lieu) qui sont le même mod que `new_meta` :
/// le mod principal du fichier existant a un id fourni par le nouveau jar. Source unique du critère : la simulation
/// ([`check_content`]) et l'installation ([`same_mod_in_instance`]) ne peuvent pas diverger. `cached` : métadonnées déjà
/// lues des jars activés (sinon relues sur le disque). Un jar illisible n'est jamais compté : dans le doute, on garde.
pub(super) fn same_mod_files(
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

pub(super) fn new_backup_id() -> String {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    format!("{ms:015}-{:03}", N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % 1000)
}

pub(super) fn write_manifest(dir: &Path, m: &Manifest) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let json = serde_json::to_vec_pretty(m).map_err(|e| Error::Other(e.to_string()))?;
    let tmp = dir.join("manifest.json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, dir.join("manifest.json"))?;
    Ok(())
}

pub(super) fn prune_backups(game_dir: &Path) {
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
pub(super) fn move_to_backup(game_dir: &Path, bdir: &Path, file: &str) -> Result<Option<Moved>> {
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

pub(super) fn restore_moved(game_dir: &Path, bdir: &Path, m: &Moved) -> Result<()> {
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
