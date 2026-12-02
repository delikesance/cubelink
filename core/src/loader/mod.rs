pub mod fabric;
pub mod forge;
mod installer_zip;
pub mod neoforge;
mod profile_install;
pub mod quilt;

use std::path::{Path, PathBuf};

use crate::types::Result;

/// Écriture atomique : fichier `.tmp` voisin puis renommage.
pub(crate) async fn write_atomic(dest: &Path, data: &[u8]) -> Result<()> {
    let mut tmp = dest.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    tokio::fs::write(&tmp, data).await?;
    if let Err(e) = tokio::fs::rename(&tmp, dest).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e.into());
    }
    Ok(())
}
