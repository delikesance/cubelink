//! Packs de ressources et shaders d'une instance : liste, ajout d'un .zip local, retrait.
//!
//! Même modèle que `mods` : noms validés par `mods::validate_file_name`, provenance dans le fichier commun
//! (clé `resourcepacks/nom` ou `shaderpacks/nom`), copie atomique sans écrasement.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::mods::{self, Provenance, MAX_CUSTOM_BYTES};
use crate::types::{Error, Result};

/// Sorte de pack gérée dans le dossier de jeu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackKind {
    Resourcepack,
    Shader,
}

impl PackKind {
    /// `resourcepack` ou `shader` (les identifiants du front).
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "resourcepack" => Ok(Self::Resourcepack),
            "shader" => Ok(Self::Shader),
            _ => Err(Error::Invalid(format!("type de pack inconnu : {s:?}"))),
        }
    }

    /// Dossier du jeu qui contient ces packs.
    pub fn dir(self) -> &'static str {
        match self {
            Self::Resourcepack => "resourcepacks",
            Self::Shader => "shaderpacks",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct PackEntry {
    /// Nom du fichier ou du dossier.
    pub file: String,
    /// Taille en octets (0 pour un dossier).
    pub size: u64,
    /// Pack décompressé (dossier).
    pub is_dir: bool,
    /// Ajouté à la main par l'utilisateur.
    pub custom: bool,
}

fn is_zip(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".zip")
}

/// Liste les `.zip` et les dossiers du dossier de packs, triés par nom (sans fichiers cachés ni options `.txt`).
pub fn list(game_dir: &Path, kind: PackKind) -> Result<Vec<PackEntry>> {
    let dir = kind.dir();
    let prov = mods::read_provenance(game_dir);
    let rd = match std::fs::read_dir(game_dir.join(dir)) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut out: Vec<PackEntry> = rd
        .flatten()
        .filter_map(|e| {
            // Seuls les noms que `remove` accepte sont listés : un « Retirer » ne doit jamais aboutir à un refus.
            let file = e
                .file_name()
                .into_string()
                .ok()
                .filter(|n| !n.starts_with('.') && mods::validate_file_name(n).is_ok())?;
            let meta = std::fs::metadata(e.path()).ok()?;
            if !(meta.is_dir() || (meta.is_file() && is_zip(&file))) {
                return None;
            }
            let custom = prov.get(&mods::provenance_key(dir, &file)).is_some_and(|p| p.source == "custom");
            Some(PackEntry { size: if meta.is_dir() { 0 } else { meta.len() }, is_dir: meta.is_dir(), custom, file })
        })
        .collect();
    out.sort_by_key(|p| p.file.to_ascii_lowercase());
    Ok(out)
}

fn unique_name(dir: &Path, name: &str) -> String {
    if !dir.join(name).exists() {
        return name.to_string();
    }
    let stem = &name[..name.len() - ".zip".len()];
    (1..).map(|i| format!("{stem}-{i}.zip")).find(|n| !dir.join(n).exists()).unwrap_or_else(|| name.to_string())
}

/// Copie un `.zip` local dans le dossier de packs (jamais d'écrasement : suffixe `-1`, `-2`…) et le marque `custom`.
pub fn add(game_dir: &Path, kind: PackKind, src: &Path) -> Result<PackEntry> {
    let name =
        src.file_name().and_then(|n| n.to_str()).ok_or_else(|| Error::Invalid("nom de fichier illisible".into()))?;
    mods::validate_file_name(name)?;
    if !is_zip(name) {
        return Err(Error::Invalid("seuls les fichiers .zip peuvent être ajoutés".into()));
    }
    let meta = std::fs::metadata(src).map_err(|_| Error::NotFound("fichier introuvable".into()))?;
    if !meta.is_file() {
        return Err(Error::Invalid("ce n'est pas un fichier".into()));
    }
    if meta.len() > MAX_CUSTOM_BYTES {
        return Err(Error::Invalid("fichier trop gros (512 Mio maximum)".into()));
    }
    let dir = game_dir.join(kind.dir());
    std::fs::create_dir_all(&dir)?;
    let final_name = unique_name(&dir, name);
    let tmp = dir.join(format!(".{final_name}.cubelink-add-{}.tmp", std::process::id()));
    let done = std::fs::copy(src, &tmp).and_then(|_| std::fs::rename(&tmp, dir.join(&final_name)));
    if let Err(e) = done {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    let custom = Provenance { source: "custom".into(), id: String::new() };
    mods::record_provenance(game_dir, &[(mods::provenance_key(kind.dir(), &final_name), custom)])?;
    Ok(PackEntry { file: final_name, size: meta.len(), is_dir: false, custom: true })
}

/// Retire un pack (fichier ou dossier), ses options `<nom>.txt` pour un shader, et sa provenance.
pub fn remove(game_dir: &Path, kind: PackKind, file: &str) -> Result<()> {
    mods::validate_file_name(file)?;
    let path = game_dir.join(kind.dir()).join(file);
    let meta = std::fs::symlink_metadata(&path).map_err(|_| Error::NotFound(format!("pack {file}")))?;
    if meta.is_dir() {
        std::fs::remove_dir_all(&path)?;
    } else {
        std::fs::remove_file(&path)?;
    }
    if kind == PackKind::Shader {
        let _ = std::fs::remove_file(game_dir.join(kind.dir()).join(format!("{file}.txt")));
    }
    mods::forget_provenance(game_dir, &[mods::provenance_key(kind.dir(), file)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn setup() -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let game = d.path().join("inst").join("minecraft");
        std::fs::create_dir_all(&game).unwrap();
        (d, game)
    }

    fn put(game: &Path, dir: &str, name: &str, body: &[u8]) {
        std::fs::create_dir_all(game.join(dir)).unwrap();
        std::fs::write(game.join(dir).join(name), body).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn retirer_un_lien_vers_un_dossier_ne_touche_pas_a_sa_cible() {
        let (d, g) = setup();
        let target = d.path().join("ailleurs");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("precieux.txt"), b"x").unwrap();
        std::fs::create_dir_all(g.join("resourcepacks")).unwrap();
        std::os::unix::fs::symlink(&target, g.join("resourcepacks").join("Lien")).unwrap();
        remove(&g, PackKind::Resourcepack, "Lien").unwrap();
        assert!(!g.join("resourcepacks/Lien").exists());
        assert!(target.join("precieux.txt").is_file());
    }

    #[test]
    fn un_nom_que_remove_refuserait_n_est_pas_liste() {
        let (_d, g) = setup();
        put(&g, "resourcepacks", "ok.zip", b"1");
        put(&g, "resourcepacks", "Pack v1..2.zip", b"1");
        let names: Vec<String> = list(&g, PackKind::Resourcepack).unwrap().into_iter().map(|p| p.file).collect();
        assert_eq!(names, vec!["ok.zip".to_string()]);
    }

    #[test]
    fn kind_parse_and_dir() {
        assert_eq!(PackKind::parse("resourcepack").unwrap().dir(), "resourcepacks");
        assert_eq!(PackKind::parse("shader").unwrap().dir(), "shaderpacks");
        assert!(PackKind::parse("mod").is_err());
    }

    #[test]
    fn list_keeps_zips_and_dirs_only() {
        let (_d, g) = setup();
        put(&g, "shaderpacks", "B.zip", b"12");
        put(&g, "shaderpacks", "B.zip.txt", b"opts");
        put(&g, "shaderpacks", ".hidden.zip", b"x");
        put(&g, "shaderpacks", "a.ZIP", b"1");
        std::fs::create_dir_all(g.join("shaderpacks/Dossier")).unwrap();
        put(&g, "resourcepacks", "autre.zip", b"1");
        let l = list(&g, PackKind::Shader).unwrap();
        let view: Vec<_> = l.iter().map(|p| (p.file.as_str(), p.size, p.is_dir)).collect();
        assert_eq!(view, vec![("a.ZIP", 1, false), ("B.zip", 2, false), ("Dossier", 0, true)]);
        assert!(list(&g.join("nope"), PackKind::Shader).unwrap().is_empty());
    }

    #[test]
    fn add_never_overwrites_and_marks_custom() {
        let (d, g) = setup();
        let src = d.path().join("Pack.zip");
        std::fs::write(&src, b"abc").unwrap();
        let a = add(&g, PackKind::Resourcepack, &src).unwrap();
        assert_eq!((a.file.as_str(), a.size, a.custom), ("Pack.zip", 3, true));
        std::fs::write(&src, b"abcd").unwrap();
        assert_eq!(add(&g, PackKind::Resourcepack, &src).unwrap().file, "Pack-1.zip");
        assert_eq!(std::fs::read(g.join("resourcepacks/Pack.zip")).unwrap(), b"abc");
        assert!(list(&g, PackKind::Resourcepack).unwrap().iter().all(|p| p.custom));
        assert!(list(&g, PackKind::Shader).unwrap().is_empty());
        assert_eq!(std::fs::read_dir(g.join("resourcepacks")).unwrap().count(), 2, "aucun temporaire résiduel");
    }

    #[test]
    fn add_rejects_non_zip_and_bad_sources() {
        let (d, g) = setup();
        let jar = d.path().join("a.jar");
        std::fs::write(&jar, b"x").unwrap();
        assert!(add(&g, PackKind::Shader, &jar).is_err());
        assert!(matches!(add(&g, PackKind::Shader, &d.path().join("absent.zip")), Err(Error::NotFound(_))));
        let dir = d.path().join("d.zip");
        std::fs::create_dir(&dir).unwrap();
        assert!(add(&g, PackKind::Shader, &dir).is_err());
        assert!(add(&g, PackKind::Shader, Path::new("")).is_err());
        assert!(!g.join("shaderpacks").exists() || list(&g, PackKind::Shader).unwrap().is_empty());
    }

    #[test]
    fn remove_deletes_file_dir_options_and_provenance() {
        let (d, g) = setup();
        let src = d.path().join("S.zip");
        std::fs::write(&src, b"abc").unwrap();
        add(&g, PackKind::Shader, &src).unwrap();
        put(&g, "shaderpacks", "S.zip.txt", b"opts");
        std::fs::create_dir_all(g.join("shaderpacks/Dossier/sub")).unwrap();
        remove(&g, PackKind::Shader, "S.zip").unwrap();
        remove(&g, PackKind::Shader, "Dossier").unwrap();
        assert!(list(&g, PackKind::Shader).unwrap().is_empty());
        assert!(!g.join("shaderpacks/S.zip.txt").exists());
        assert!(mods::read_provenance(&g).is_empty());
        assert!(matches!(remove(&g, PackKind::Shader, "S.zip"), Err(Error::NotFound(_))));
    }

    #[test]
    fn remove_refuses_path_traversal() {
        let (_d, g) = setup();
        put(&g, "resourcepacks", "ok.zip", b"1");
        put(&g, "mods", "a.jar", b"1");
        for bad in ["../mods/a.jar", "..", "a/b.zip", "a\\b.zip", "", ".hidden"] {
            assert!(remove(&g, PackKind::Resourcepack, bad).is_err(), "{bad:?}");
        }
        assert!(g.join("mods/a.jar").is_file() && g.join("resourcepacks/ok.zip").is_file());
    }
}
