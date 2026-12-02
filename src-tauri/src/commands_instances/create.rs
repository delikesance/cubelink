//! Création et import d'instances : liste, création, import .mrpack et provenance du pack, versions de Minecraft.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use core_lib::instance::{MAX_RAM_MB, MIN_RAM_MB};
use core_lib::mojang::versions::release_ids;
use core_lib::mrpack::{self, ImportOptions, PackKind, PlainSpec};
use core_lib::types::{Instance, LoaderSpec, PackOrigin};

use super::validate::{validate_create, validate_mrpack_path};
use crate::error::user_msg;
use crate::install::{ensure_game, resolve_loader_version, JavaSetting, Progress};
use crate::state::AppState;

impl AppState {
    pub fn instances_list(&self) -> Vec<Instance> {
        self.instances.list()
    }

    pub async fn instances_create(
        &self,
        name: String,
        minecraft: String,
        loader: LoaderSpec,
        ram_mb: u32,
    ) -> Result<Instance, String> {
        validate_create(&name, &minecraft, &loader, ram_mb)?;
        let version = resolve_loader_version(&minecraft, &loader).await.map_err(|e| user_msg(&e))?;
        let spec = LoaderSpec { loader: loader.loader, version };
        let inst = self.instances.create(name.trim(), &minecraft, spec, ram_mb).map_err(|e| user_msg(&e))?;
        let _ = self.instances.mark_custom(&inst.id);
        self.prepare_game_best_effort(&inst).await;
        Ok(inst)
    }

    /// Prépare le jeu (loader, Java, assets) juste après une création ou un import, « au mieux » : un échec (réseau coupé, Mojang
    /// ou Adoptium indisponible…) ne supprime jamais l'instance, qui est valide ; `ensure_game` est idempotent et reprendra au
    /// premier lancement. La progression passe par `import://progress`, l'échec par `import://deferred`. Renvoie `true` si le jeu est prêt.
    pub(super) async fn prepare_game_best_effort(&self, inst: &Instance) -> bool {
        let emit = self.emit.clone();
        let progress: Progress =
            Arc::new(move |message| emit("import://progress", serde_json::json!({ "message": message })));
        let java = JavaSetting::global(self.settings_get().java_path);
        let r = ensure_game(&self.paths, inst, java, progress).await;
        self.note_prepare_result(inst, r.map(|_| ()))
    }

    /// Suite d'une préparation : sur échec, journalise et annonce `import://deferred` (l'instance reste).
    pub(super) fn note_prepare_result(&self, inst: &Instance, r: core_lib::types::Result<()>) -> bool {
        match r {
            Ok(()) => true,
            Err(e) => {
                let message = user_msg(&e);
                eprintln!("[Cubelink] préparation du jeu différée pour l'instance {} : {message}", inst.id);
                self.emit_event(
                    "import://deferred",
                    &serde_json::json!({ "instance_id": inst.id, "message": message }),
                );
                false
            }
        }
    }

    /// Importe un modpack : `.mrpack` (Modrinth), zip CurseForge (`manifest.json`, sans clé API ; les mods introuvables sont signalés par `import://warning`) ou
    /// zip générique (contenu d'instance brut, avec nom / version de Minecraft / loader choisis par l'utilisateur).
    pub async fn instances_import_mrpack(
        &self,
        path: &str,
        name: Option<String>,
        minecraft: Option<String>,
        loader: Option<LoaderSpec>,
        ram_mb: Option<u32>,
    ) -> Result<Instance, String> {
        let (inst, missing) = self.import_pack_file(path, name, minecraft, loader, ram_mb, None, None).await?;
        if !missing.is_empty() {
            self.emit_event("import://warning", &serde_json::json!({ "missing": missing }));
        }
        Ok(inst)
    }

    /// Cœur de l'import : renvoie l'instance et les mods CurseForge introuvables (sans émettre d'événement).
    ///
    /// `origin` : projet et version du catalogue quand l'appelant les connaît (installation depuis Parcourir).
    /// Sans `origin`, un `.mrpack` est reconnu par son empreinte SHA-1 auprès de Modrinth (meilleur effort :
    /// hors ligne, pack modifié ou non publié, l'import réussit quand même, sans origine).
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn import_pack_file(
        &self,
        path: &str,
        name: Option<String>,
        minecraft: Option<String>,
        loader: Option<LoaderSpec>,
        ram_mb: Option<u32>,
        progress: Option<core_lib::mrpack::FilesProgress>,
        origin: Option<PackOrigin>,
    ) -> Result<(Instance, Vec<String>), String> {
        let file = validate_mrpack_path(path)?;
        // Sans choix : « Par défaut » (la valeur globale, lue à chaque lancement).
        let ram_mb = ram_mb.unwrap_or(core_lib::instance::RAM_DEFAULT);
        if ram_mb != core_lib::instance::RAM_DEFAULT && !(MIN_RAM_MB..=MAX_RAM_MB).contains(&ram_mb) {
            return Err(format!("la mémoire doit être comprise entre {MIN_RAM_MB} et {MAX_RAM_MB} Mo"));
        }
        let mut opts = ImportOptions { ram_mb, ..ImportOptions::default() };
        if crate::test_hooks::hooks().test_mode {
            // Mode test seulement : télécharge depuis le faux Modrinth en loopback.
            opts.allowed_hosts.extend(["127.0.0.1".to_string(), "localhost".to_string()]);
            opts.allow_http = true;
        }
        let kind = {
            let f = file.clone();
            tokio::task::spawn_blocking(move || mrpack::detect(&f))
                .await
                .map_err(|_| "import interrompu".to_string())?
                .map_err(|e| user_msg(&e))?
        };
        let hash_target = (origin.is_none() && kind == PackKind::Modrinth).then(|| file.clone());
        let (instances, index, store_root) = (self.instances.clone(), self.store.clone(), self.paths.store.clone());
        let cancel = Arc::new(AtomicBool::new(false));
        // Les futurs d'import ne sont pas prouvés `Send` par rustc : on les exécute sur un thread dédié.
        let handle = tokio::runtime::Handle::current();
        let mut missing: Vec<String> = Vec::new();
        let result = match kind {
            PackKind::Modrinth => {
                tokio::task::spawn_blocking(move || {
                    handle.block_on(mrpack::import(&file, &instances, &store_root, &index, &opts, progress, cancel))
                })
                .await
            }
            PackKind::CurseForge => {
                let r = tokio::task::spawn_blocking(move || {
                    let cf = crate::commands_browse::cf_resolver();
                    handle.block_on(mrpack::import_curseforge(
                        &file,
                        &cf,
                        &instances,
                        &store_root,
                        &index,
                        &opts,
                        progress,
                        cancel,
                    ))
                })
                .await;
                r.map(|res| {
                    res.map(|c| {
                        missing = c.missing;
                        c.instance
                    })
                })
            }
            PackKind::Plain => {
                let (Some(minecraft), Some(loader)) = (minecraft, loader) else {
                    return Err(
                        "ce zip ne contient pas de métadonnées : choisis la version de Minecraft et le loader".into()
                    );
                };
                let default_name = file.file_stem().and_then(|s| s.to_str()).unwrap_or("Modpack").to_string();
                let name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or(default_name);
                validate_create(&name, &minecraft, &loader, opts.ram_mb)?;
                let version = resolve_loader_version(&minecraft, &loader).await.map_err(|e| user_msg(&e))?;
                let spec = PlainSpec { name, minecraft, loader: LoaderSpec { loader: loader.loader, version } };
                tokio::task::spawn_blocking(move || {
                    handle.block_on(mrpack::import_plain(&file, &spec, &instances, &store_root, &index, &opts, cancel))
                })
                .await
            }
        };
        let inst = result.map_err(|_| "import interrompu".to_string())?.map_err(|e| user_msg(&e))?;
        // Les mods sont déjà installés : un échec de préparation du jeu ne doit pas les effacer.
        self.prepare_game_best_effort(&inst).await;
        let inst = self.attach_pack_origin(&crate::commands_browse::providers(), inst, origin, hash_target).await;
        Ok((inst, missing))
    }

    /// Enregistre l'origine du modpack sur l'instance importée : celle de l'appelant si elle est connue, sinon
    /// (`.mrpack` local) celle que Modrinth reconnaît à l'empreinte du fichier. Meilleur effort : sans origine ou en cas
    /// d'échec, l'instance est rendue telle quelle.
    pub(super) async fn attach_pack_origin(
        &self,
        p: &core_lib::browse::Providers,
        inst: Instance,
        origin: Option<PackOrigin>,
        hash_target: Option<PathBuf>,
    ) -> Instance {
        let origin = match (origin, hash_target) {
            (Some(o), _) => Some(o),
            (None, Some(f)) => core_lib::browse::resolve_pack_origin(p, &f).await,
            (None, None) => None,
        };
        let Some(o) = origin else { return inst };
        match self.instances.set_pack(&inst.id, Some(o.clone())) {
            Ok(updated) => {
                // Le relevé écrit à l'import n'a pas d'origine : sans elle, la mise à jour retéléchargerait l'ancien pack.
                if let Err(e) =
                    self.instances.game_dir(&inst.id).and_then(|g| core_lib::modpack_update::stamp_origin(&g, &o))
                {
                    eprintln!("[Cubelink] relevé du modpack non daté pour {} : {e}", inst.id);
                }
                updated
            }
            Err(e) => {
                eprintln!("[Cubelink] origine du modpack non enregistrée pour {} : {e}", inst.id);
                inst
            }
        }
    }

    pub async fn minecraft_versions(&self) -> Result<Vec<String>, String> {
        let m = crate::install::versions_client().fetch_manifest().await.map_err(|e| user_msg(&e))?;
        Ok(release_ids(&m))
    }
}
