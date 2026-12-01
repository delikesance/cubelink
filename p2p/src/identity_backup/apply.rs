//! Import, seconde étape : application de l'import en attente au démarrage, avec reprise et sauvegarde `.bak`.

use std::path::{Path, PathBuf};

use zeroize::Zeroizing;

use super::export::write_replace;
use super::{io, BackupError, DB_FILE, KEY_FILE, PENDING_DIR, STAMP_FILE};

pub(super) fn same_content(a: &Path, b: &Path) -> bool {
    matches!((std::fs::read(a), std::fs::read(b)), (Ok(x), Ok(y)) if x == y)
}

pub(super) fn bak_name(path: &Path, stamp: &str) -> PathBuf {
    let mut n = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    n.push(format!(".bak-{stamp}"));
    path.with_file_name(n)
}

/// Copie `from` en `to` de façon atomique (remplace `to`).
pub(super) fn copy_replace(from: &Path, to: &Path) -> Result<(), BackupError> {
    let data = Zeroizing::new(std::fs::read(from).map_err(|e| io("lecture du fichier", e))?);
    write_replace(to, &data)
}

/// Nombre de démarrages après lesquels une restauration qui échoue toujours sur une erreur d'E/S est abandonnée.
pub(super) const MAX_APPLY_LAUNCHES: u32 = 3;
/// Fichier compteur déposé dans `import-pending/` après un échec d'E/S.
pub(super) const ATTEMPTS_FILE: &str = "attempts";
/// Réessais au sein d'un même démarrage (Windows : l'ancien processus peut encore tenir `friends.db` ouverte
/// pendant quelques instants après `app.restart()`), et pause entre deux.
pub(super) const APPLY_RETRIES: u32 = 20;
pub(super) const APPLY_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(250);

/// Fichiers `friends.db*` de `dir` encore ouverts par ce processus (Linux : `/proc/self/fd`).
/// Ailleurs que sous Linux, aucune mesure n'est possible : la liste est vide (la CI Windows vérifie le renommage pour de vrai).
#[cfg(all(test, not(target_os = "linux")))]
pub(super) fn open_db_files(_dir: &Path) -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(all(test, target_os = "linux"))]
pub(super) fn open_db_files(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir("/proc/self/fd")
        .unwrap()
        .filter_map(|e| std::fs::read_link(e.ok()?.path()).ok())
        .filter(|p| {
            p.parent() == Some(dir) && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("friends.db"))
        })
        .collect()
}

/// Applique une restauration déposée par [`stage_import`]. À appeler au tout début du démarrage, avant l'ouverture
/// de l'identité et de la base. Sans restauration en attente : ne fait rien (`Ok(false)`).
/// `hearth_dir` : dossier des groupes Hearth, lié à l'identité ; quand la clé change, il est mis de côté en
/// `hearth.bak-<horodatage>` (sinon des groupes de l'ancienne clé resteraient chargés sous la nouvelle).
///
/// Reprenable : le dossier en attente n'est supprimé qu'à la fin ; rejouée après un arrêt brutal, l'application
/// saute ce qui est déjà en place. L'ancienne identité n'est jamais absente du disque (copie `.bak`, puis
/// remplacement atomique). En cas d'échec, les anciens fichiers sont remis. Une erreur d'E/S (fichier verrouillé)
/// est réessayée quelques secondes, puis la restauration reste en attente pour le démarrage suivant (trois au
/// plus) ; une restauration invalide est abandonnée tout de suite.
pub fn apply_pending_import(p2p_dir: &Path, hearth_dir: Option<&Path>) -> Result<bool, BackupError> {
    apply_pending_import_with(p2p_dir, hearth_dir, APPLY_RETRIES, APPLY_RETRY_DELAY)
}

pub(super) fn apply_pending_import_with(
    p2p_dir: &Path,
    hearth_dir: Option<&Path>,
    retries: u32,
    delay: std::time::Duration,
) -> Result<bool, BackupError> {
    let pending = p2p_dir.join(PENDING_DIR);
    // Un dépôt interrompu avant son renommage final n'est jamais appliqué.
    let _ = std::fs::remove_dir_all(p2p_dir.join(format!("{PENDING_DIR}.tmp")));
    if !pending.exists() {
        return Ok(false);
    }
    let launches: u32 =
        std::fs::read_to_string(pending.join(ATTEMPTS_FILE)).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    let mut res = apply_inner(p2p_dir, hearth_dir, &pending);
    for _ in 0..retries {
        if !matches!(res, Err(BackupError::Io(_))) {
            break;
        }
        std::thread::sleep(delay);
        res = apply_inner(p2p_dir, hearth_dir, &pending);
    }
    match &res {
        // Fichier encore verrouillé : la restauration reste en attente, rejouée au prochain démarrage.
        Err(BackupError::Io(_)) if launches + 1 < MAX_APPLY_LAUNCHES => {
            let _ = std::fs::write(pending.join(ATTEMPTS_FILE), (launches + 1).to_string());
        }
        // Réussie, invalide ou trop de démarrages ratés : terminée, on ne la rejoue pas.
        _ => {
            let _ = std::fs::remove_dir_all(&pending);
        }
    }
    res.map(|()| true)
}

pub(super) fn apply_inner(p2p_dir: &Path, hearth_dir: Option<&Path>, pending: &Path) -> Result<(), BackupError> {
    // Contrainte Windows rejouée sous Linux : rien ne doit tenir `friends.db*` ouvert pendant l'échange de fichiers.
    #[cfg(all(test, target_os = "linux"))]
    assert_eq!(
        open_db_files(p2p_dir),
        Vec::<PathBuf>::new(),
        "friends.db* est encore ouvert : Windows refuserait le renommage"
    );
    let new_key = pending.join(KEY_FILE);
    let new_db = pending.join(DB_FILE);
    let key_ok = std::fs::metadata(&new_key).map(|m| m.len() == 32).unwrap_or(false);
    if !key_ok {
        return Err(BackupError::Invalid("restauration en attente incomplète, ignorée".into()));
    }
    let stamp = std::fs::read_to_string(pending.join(STAMP_FILE))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .unwrap_or_else(|| crate::util::now_secs().to_string());

    let cur_db = p2p_dir.join(DB_FILE);
    let cur_key = p2p_dir.join(KEY_FILE);
    let side_files = [p2p_dir.join("friends.db-wal"), p2p_dir.join("friends.db-shm")];
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new(); // (sauvegarde, emplacement d'origine)

    let step = (|| -> Result<(), BackupError> {
        // 1. Amis : l'ancienne base (et son journal) part en .bak, la nouvelle est copiée en place.
        if new_db.is_file() && !(cur_db.is_file() && same_content(&new_db, &cur_db)) {
            for orig in std::iter::once(&cur_db).chain(side_files.iter()) {
                if orig.exists() {
                    let bak = bak_name(orig, &stamp);
                    std::fs::rename(orig, &bak).map_err(|e| io("sauvegarde de l'ancienne liste d'amis", e))?;
                    moved.push((bak, orig.clone()));
                }
            }
            copy_replace(&new_db, &cur_db)?;
        }
        // 2. Identité, en dernier : c'est le point de validation. La clé actuelle est copiée en .bak d'abord.
        if !(cur_key.is_file() && same_content(&new_key, &cur_key)) {
            // Les groupes Hearth sont liés à l'ancienne clé : mis de côté avant qu'elle change (reprenable : absent = fait).
            if let Some(h) = hearth_dir.filter(|h| h.exists()) {
                let bak = bak_name(h, &stamp);
                std::fs::rename(h, &bak).map_err(|e| io("mise de côté des groupes Hearth", e))?;
                moved.push((bak, h.to_path_buf()));
            }
            if cur_key.exists() {
                copy_replace(&cur_key, &bak_name(&cur_key, &stamp))?;
            }
            copy_replace(&new_key, &cur_key)?;
        }
        Ok(())
    })();

    if let Err(e) = step {
        // Retour arrière : les anciens fichiers reprennent leur place, l'ancienne identité reste en service.
        for (bak, orig) in moved.iter().rev() {
            let _ = std::fs::remove_file(orig);
            let _ = std::fs::rename(bak, orig);
        }
        return Err(e);
    }
    Ok(())
}
