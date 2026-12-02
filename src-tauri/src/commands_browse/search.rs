//! Recherche, versions et installation depuis le catalogue (mods, modpacks).

use std::path::Path;
use std::sync::Arc;

use core_lib::browse::{
    BrowseInstallInput, BrowseKind, BrowsePage, BrowseQuery, BrowseSource, BrowseVersion, Providers,
};
use core_lib::mod_fix::ContentCheck;
use core_lib::providers::modrinth_dl::DlOptions;
use core_lib::types::Instance;
use core_lib::{browse, mod_fix};
use serde::Serialize;

use super::providers::providers;
use crate::error::user_msg;
use crate::state::AppState;

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct BrowseInstallResult {
    pub instance: Instance,
    /// Noms des fichiers posés dans l'instance (modpack : vide).
    pub installed: Vec<String>,
    pub missing: Vec<String>,
}

#[derive(Serialize, Clone)]
pub(super) struct ProgressEvent<'a> {
    pub(super) done: u32,
    pub(super) total: u32,
    pub(super) label: &'a str,
}

/// Identifiant de version : `[A-Za-z0-9_-]`, 1 à 64 caractères pour Modrinth ; chiffres seulement pour CurseForge
/// (identifiant de fichier).
pub(super) fn valid_version_id(source: &str, id: &str) -> bool {
    let ok = |b: u8| {
        if source == "curseforge" {
            b.is_ascii_digit()
        } else {
            b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
        }
    };
    (1..=64).contains(&id.len()) && id.bytes().all(ok)
}

/// Loader déclaré par le pack téléchargé (`.mrpack` ou zip CurseForge).
pub(super) fn pack_loader(file: &Path) -> core_lib::types::Result<core_lib::types::LoaderSpec> {
    match core_lib::mrpack::detect(file)? {
        core_lib::mrpack::PackKind::CurseForge => core_lib::cf_pack::manifest_loader(file),
        _ => Ok(core_lib::mrpack::parse_index(file)?.loader),
    }
}

pub(super) fn uuid_like() -> String {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{n:x}-{}", std::process::id())
}

impl AppState {
    pub(super) fn emit_browse_progress(&self, done: u32, total: u32, label: &str) {
        self.emit_event("browse://progress", &ProgressEvent { done, total, label });
    }

    pub async fn browse_search(&self, query: BrowseQuery) -> Result<BrowsePage, String> {
        browse::search(&providers(), &query).await.map_err(|e| user_msg(&e))
    }

    pub async fn browse_versions(
        &self,
        source: &str,
        id: &str,
        kind: &str,
        minecraft: Option<&str>,
        loader: Option<&str>,
    ) -> Result<Vec<BrowseVersion>, String> {
        browse::versions(&providers(), source, id, kind, minecraft, loader).await.map_err(|e| user_msg(&e))
    }

    /// Mod : compatibilité avec l'instance avant installation (déjà installé, version recommandée, blocages). Pack de ressources / shader : `installed` seulement.
    pub async fn browse_check(
        &self,
        source: &str,
        id: &str,
        kind: &str,
        instance_id: &str,
        version_id: Option<&str>,
    ) -> Result<ContentCheck, String> {
        let source = BrowseSource::parse(source).map_err(|e| user_msg(&e))?;
        let kind = BrowseKind::parse(kind).map_err(|e| user_msg(&e))?;
        if kind == BrowseKind::Modpack {
            return Ok(ContentCheck::default());
        }
        let (inst, dir) = self.instance_game_dir(instance_id)?;
        if kind != BrowseKind::Mod {
            // Pack de ressources / shader : seulement l'état « installé » (pas de simulation de compatibilité).
            return Ok(browse::installed_check(&dir, kind, source, id));
        }
        let p = providers();
        mod_fix::check_content(
            &p,
            &inst.minecraft,
            inst.loader.loader,
            &dir,
            &self.paths.store,
            &self.store,
            &DlOptions::default(),
            source,
            id,
            version_id,
        )
        .await
        .map_err(|e| user_msg(&e))
    }

    pub async fn browse_install(&self, mut input: BrowseInstallInput) -> Result<BrowseInstallResult, String> {
        let p = providers();
        let dl = DlOptions::default();
        let cb = |d: u32, t: u32, l: &str| self.emit_browse_progress(d, t, l);
        if input.kind == BrowseKind::Modpack {
            return self.install_modpack(&p, &input, &dl).await;
        }
        let id = input.instance_id.as_deref().ok_or("choisis l'instance dans laquelle installer ce contenu")?;
        let (inst, game_dir) = self.instance_game_dir(id)?;
        self.ensure_not_running(id)?;
        if input.kind == BrowseKind::Mod {
            // Jamais un mod qui casserait le pack : version choisie vérifiée, sinon la version recommandée.
            let c = mod_fix::check_content(
                &p,
                &inst.minecraft,
                inst.loader.loader,
                &game_dir,
                &self.paths.store,
                &self.store,
                &dl,
                input.source,
                &input.id,
                input.version_id.as_deref(),
            )
            .await
            .map_err(|e| user_msg(&e))?;
            match &input.version_id {
                Some(v) => {
                    if let Some(vd) = c.verdicts.iter().find(|x| x.version_id == *v).filter(|x| !x.ok) {
                        return Err(format!(
                            "Cette version n'est pas compatible avec les mods du pack : {}",
                            vd.problems.join(" ; ")
                        ));
                    }
                }
                None => match c.recommended {
                    Some(r) => input.version_id = Some(r),
                    None if !c.blockers.is_empty() => {
                        return Err(format!(
                            "Aucune version compatible avec les mods du pack : {}",
                            c.blockers.join(" ; ")
                        ))
                    }
                    None => {}
                },
            }
        }
        let report = browse::install_content(&p, &input, &inst, &game_dir, &self.paths.store, &self.store, &dl, &cb)
            .await
            .map_err(|e| user_msg(&e))?;
        let instance = self.instances.get(id).map_err(|e| user_msg(&e))?;
        Ok(BrowseInstallResult { instance, installed: report.installed, missing: report.missing })
    }

    pub(super) async fn install_modpack(
        &self,
        p: &Providers,
        input: &BrowseInstallInput,
        dl: &DlOptions,
    ) -> Result<BrowseInstallResult, String> {
        let tmp = self.paths.root.join("tmp").join(format!("browse-{}", uuid_like()));
        let cb = |d: u32, t: u32, l: &str| self.emit_browse_progress(d, t, l);
        let (file, origin) =
            browse::fetch_modpack(p, input, &self.paths.store, &self.store, &tmp, dl, &cb).await.map_err(|e| {
                let _ = std::fs::remove_dir_all(&tmp);
                user_msg(&e)
            })?;
        let me_emit = self.emit.clone();
        let progress: core_lib::mrpack::FilesProgress = Arc::new(move |d, t| {
            me_emit(
                "browse://progress",
                serde_json::json!({ "done": d, "total": t, "label": "Installation du modpack" }),
            );
        });
        let res = self
            .import_pack_file(&file.display().to_string(), None, None, None, input.ram_mb, Some(progress), Some(origin))
            .await;
        let _ = std::fs::remove_dir_all(&tmp);
        let (instance, missing) = res?;
        // Illustrations : meilleur effort, un échec n'affecte jamais l'installation. L'origine est déjà posée sur
        // l'instance (import_pack_file) : elles ne sont pas cherchées par nom.
        let instance = core_lib::art::try_apply_art(p, &self.instances, instance, input.source, &input.id).await;
        Ok(BrowseInstallResult { instance, installed: Vec::new(), missing })
    }
}
