//! Opérations de fichiers qui supportent les verrous passagers de Windows : juste après une écriture, l'antivirus ou
//! l'indexation gardent parfois un fichier ouvert et un renommage échoue (« Access is denied », os error 5) alors qu'il
//! passera quelques centaines de millisecondes plus tard.

use std::io::{ErrorKind, Result};
use std::path::Path;
use std::time::Duration;

/// Tentatives d'un renommage refusé avant d'abandonner (environ 2 s en tout).
const RENAME_TRIES: u32 = 10;
const RENAME_PAUSE: Duration = Duration::from_millis(200);

/// `std::fs::rename`, retenté tant que le système répond « accès refusé ». Toute autre erreur revient aussitôt.
pub async fn rename_patiently(from: &Path, to: &Path) -> Result<()> {
    let mut attempt = 1;
    loop {
        match std::fs::rename(from, to) {
            Err(e) if e.kind() == ErrorKind::PermissionDenied && attempt < RENAME_TRIES => {
                attempt += 1;
                tokio::time::sleep(RENAME_PAUSE).await;
            }
            other => return other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn renomme_un_dossier() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("world"), dir.path().join("orphans-world"));
        std::fs::create_dir(&from).unwrap();
        std::fs::write(from.join("level.dat"), b"x").unwrap();
        rename_patiently(&from, &to).await.unwrap();
        assert_eq!(std::fs::read(to.join("level.dat")).unwrap(), b"x");
        assert!(!from.exists());
    }

    #[tokio::test]
    async fn une_source_absente_echoue_aussitot() {
        let dir = tempfile::tempdir().unwrap();
        let started = std::time::Instant::now();
        let e = rename_patiently(&dir.path().join("absent"), &dir.path().join("b")).await.unwrap_err();
        assert_eq!(e.kind(), ErrorKind::NotFound);
        assert!(started.elapsed() < RENAME_PAUSE, "aucune nouvelle tentative hors « accès refusé »");
    }
}
