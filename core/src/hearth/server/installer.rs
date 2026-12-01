//! `ServerInstaller` : installation du serveur par loader et choix du Java.

use super::install_files::{
    detect_forge_launch, file_sha1_matches, get_limited, read_record, remove_install_artifacts, require_https,
    run_installer, write_atomic,
};
use super::install_types::{
    check_token, loader_name, InstallRequest, InstalledServer, ServerInstaller, ServerSources, ServerVersionJson,
    INSTALLER_JAR_MAX, LAUNCHER_JAR_MAX, LIST_MAX, RECORD_FILE, SERVER_JAR_MAX, VERSION_JSON_MAX,
};
use super::*;

/// Trouve un Java de version majeure `major` (ou compatible), l'installe au besoin dans `java_root`. `configured`
/// (réglage global de l'utilisateur) n'est qu'un candidat : il est utilisé s'il existe et que sa version convient (ou ne
/// se lit pas), sinon il est ignoré (journal) et on choisit ou installe le bon Java.
pub async fn resolve_java(java_root: &Path, major: u32, configured: Option<&Path>) -> Result<PathBuf> {
    if let Some(p) = configured {
        if p.is_file() {
            let probe = p.to_path_buf();
            let verdict = tokio::task::spawn_blocking(move || check_configured(&probe, major))
                .await
                .map_err(|_| Error::Other("vérification de Java interrompue".into()))?;
            match verdict {
                ConfiguredJava::Fits | ConfiguredJava::Unprobeable => return Ok(p.to_path_buf()),
                ConfiguredJava::Mismatch { found } => {
                    tracing::warn!("Java {found} des Paramètres ignoré : le serveur demande Java {major}");
                }
            }
        } else {
            tracing::warn!("Java des Paramètres introuvable, ignoré : le serveur demande Java {major}");
        }
    }
    let dirs = default_search_dirs(java_root);
    let installs = tokio::task::spawn_blocking(move || find_installed(&dirs))
        .await
        .map_err(|_| Error::Other("recherche de Java interrompue".into()))?;
    if let Some(i) = select_for(major, &installs) {
        return Ok(i.path.clone());
    }
    let pkg = java_install::resolve_package(major, java_install::host_os(), java_install::host_arch()).await?;
    let cancel = Arc::new(AtomicBool::new(false));
    Ok(java_install::install(&pkg, java_root, |_, _| {}, cancel).await?.java_exe)
}
impl ServerInstaller {
    pub fn new() -> Self {
        Self::with_sources(ServerSources::default())
    }

    pub fn with_sources(sources: ServerSources) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .timeout(Duration::from_secs(600))
            .user_agent("Cubelink")
            .build()
            .unwrap_or_default();
        Self { http, sources }
    }

    /// Installe (ou réutilise) le serveur de `req`. Idempotent : une installation valide pour la même clé est
    /// rendue telle quelle, le monde, les mods et la configuration ne sont jamais touchés.
    pub async fn install(&self, req: &InstallRequest) -> Result<InstalledServer> {
        check_token("version Minecraft", &req.minecraft)?;
        if req.loader.loader != Loader::Vanilla {
            check_token("version du loader", &req.loader.version).or_else(|e| {
                if req.loader.version.is_empty() {
                    Ok(())
                } else {
                    Err(e)
                }
            })?;
        }
        let say = |m: &str| {
            if let Some(p) = &req.progress {
                p(m);
            }
        };
        tokio::fs::create_dir_all(&req.dir).await?;
        let loader_version = self.resolve_loader_version(&req.minecraft, &req.loader).await?;
        let key = format!("{}-{}-{}", loader_name(req.loader.loader), req.minecraft, loader_version);
        if let Some(rec) = read_record(&req.dir).await {
            if rec.key == key && rec.required_files.iter().all(|f| req.dir.join(f).is_file()) {
                return Ok(rec);
            }
        }

        say(&format!("Lecture des versions Minecraft {}…", req.minecraft));
        let (server_dl, declared_java) = self.vanilla_meta(&req.minecraft).await?;
        let java_major = required_java_major(&req.minecraft, declared_java);
        remove_install_artifacts(&req.dir).await?;

        let (args, required_files) = match req.loader.loader {
            Loader::Vanilla => {
                say("Téléchargement du serveur Minecraft…");
                self.place_vanilla_jar(&server_dl, req, "server.jar").await?;
                (vec!["-jar".into(), "server.jar".into(), "nogui".into()], vec!["server.jar".to_string()])
            }
            Loader::Fabric => self.install_fabric(req, &loader_version, &server_dl, &say).await?,
            Loader::Quilt => {
                let java = resolve_java(&req.java_root, java_major, req.java_override.as_deref()).await?;
                self.install_quilt(req, &loader_version, &java, &say).await?
            }
            Loader::Forge | Loader::NeoForge => {
                let java = resolve_java(&req.java_root, java_major, req.java_override.as_deref()).await?;
                self.install_forge_like(req, &loader_version, &java, &say).await?
            }
        };
        let rec = InstalledServer {
            dir: req.dir.clone(),
            key,
            minecraft: req.minecraft.clone(),
            loader_version,
            java_major,
            args,
            required_files,
        };
        let body = serde_json::to_vec_pretty(&rec).map_err(|e| Error::Other(e.to_string()))?;
        write_atomic(&req.dir.join(RECORD_FILE), &body).await?;
        Ok(rec)
    }

    async fn resolve_loader_version(&self, mc: &str, spec: &LoaderSpec) -> Result<String> {
        if !spec.version.is_empty() || spec.loader == Loader::Vanilla {
            return Ok(spec.version.clone());
        }
        let none = |l: &str| Error::NotFound(format!("aucune version stable de {l} pour Minecraft {mc}"));
        match spec.loader {
            Loader::Vanilla => Ok(String::new()),
            Loader::Fabric => {
                let c = FabricClient::with_meta_url(&self.sources.fabric_meta_url);
                crate::loader::fabric::latest_stable(&c.list_loader_versions(mc).await?)
                    .map(|v| v.version.clone())
                    .ok_or_else(|| none("Fabric"))
            }
            Loader::Quilt => {
                let c = QuiltClient::with_meta_url(&self.sources.quilt_meta_url);
                crate::loader::quilt::latest_stable(&c.list_loader_versions(mc).await?)
                    .map(|v| v.version.clone())
                    .ok_or_else(|| none("Quilt"))
            }
            Loader::Forge => {
                let c = ForgeClient::new();
                match c.recommended(mc).await {
                    Ok(v) => Ok(v),
                    Err(Error::NotFound(_)) => c.latest(mc).await,
                    Err(e) => Err(e),
                }
            }
            Loader::NeoForge => NeoForgeClient::new().latest_stable(mc).await,
        }
    }

    /// Jar serveur Mojang et version de Java requise, d'après le manifeste officiel (SHA-1 du JSON vérifié).
    async fn vanilla_meta(&self, mc: &str) -> Result<(DownloadInfo, Option<u32>)> {
        let manifest = VersionsClient::with_manifest_url(&self.sources.manifest_url).fetch_manifest().await?;
        let entry = manifest.find(mc)?;
        require_https(&entry.url, &self.sources.manifest_url)?;
        let bytes = get_limited(&self.http, &entry.url, VERSION_JSON_MAX as u64).await?;
        let actual = sha1_hex(&bytes);
        if !actual.eq_ignore_ascii_case(&entry.sha1) {
            return Err(Error::Integrity { expected: entry.sha1.to_lowercase(), actual });
        }
        let v: ServerVersionJson = serde_json::from_slice(&bytes)
            .map_err(|e| Error::Network(format!("JSON de version {mc} invalide : {e}")))?;
        let dl = v
            .downloads
            .server
            .ok_or_else(|| Error::NotFound(format!("serveur Minecraft {mc} (pas de jar serveur publié)")))?;
        Ok((dl, v.java_version.map(|j| j.major_version)))
    }

    /// Place le jar serveur vanilla sous `<dir>/<name>` (cache par SHA-1, taille et SHA-1 vérifiés).
    async fn place_vanilla_jar(&self, dl: &DownloadInfo, req: &InstallRequest, name: &str) -> Result<()> {
        let sha1 = dl.sha1.to_ascii_lowercase();
        if sha1.len() != 40 || !sha1.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::Invalid("SHA-1 du serveur Mojang mal formé".into()));
        }
        let dest = req.dir.join(name);
        let cached = req.jar_cache.as_ref().map(|c| c.join(format!("server-{sha1}.jar")));
        if let Some(c) = &cached {
            if file_sha1_matches(c, &sha1).await {
                tokio::fs::copy(c, &dest).await?;
                return Ok(());
            }
        }
        require_https(&dl.url, &self.sources.manifest_url)?;
        let bytes = get_limited(&self.http, &dl.url, SERVER_JAR_MAX).await?;
        let actual = sha1_hex(&bytes);
        if actual != sha1 || (dl.size != 0 && bytes.len() as u64 != dl.size) {
            return Err(Error::Integrity { expected: sha1, actual });
        }
        write_atomic(&dest, &bytes).await?;
        if let Some(c) = &cached {
            if let Some(parent) = c.parent() {
                let _ = tokio::fs::create_dir_all(parent).await;
            }
            // Le cache est une commodité : son échec n'arrête pas l'installation.
            let _ = write_atomic(c, &bytes).await;
        }
        Ok(())
    }

    async fn install_fabric(
        &self,
        req: &InstallRequest,
        loader_version: &str,
        server_dl: &DownloadInfo,
        say: &dyn Fn(&str),
    ) -> Result<(Vec<String>, Vec<String>)> {
        #[derive(Deserialize)]
        struct Inst {
            version: String,
            #[serde(default)]
            stable: bool,
        }
        check_token("version du loader", loader_version)?;
        say("Recherche de l'installeur Fabric…");
        let url = format!("{}/v2/versions/installer", self.sources.fabric_meta_url.trim_end_matches('/'));
        let list: Vec<Inst> = serde_json::from_slice(&get_limited(&self.http, &url, LIST_MAX as u64).await?)
            .map_err(|e| Error::Network(format!("liste des installeurs Fabric invalide : {e}")))?;
        let installer = list
            .iter()
            .find(|i| i.stable)
            .or(list.first())
            .ok_or_else(|| Error::NotFound("installeur Fabric".into()))?;
        check_token("version de l'installeur Fabric", &installer.version)?;
        say("Téléchargement du lanceur de serveur Fabric…");
        let url = format!(
            "{}/v2/versions/loader/{}/{}/{}/server/jar",
            self.sources.fabric_meta_url.trim_end_matches('/'),
            req.minecraft,
            loader_version,
            installer.version
        );
        let jar = get_limited(&self.http, &url, LAUNCHER_JAR_MAX).await.map_err(|e| match e {
            Error::NotFound(_) => Error::NotFound(format!("Fabric {loader_version} pour Minecraft {}", req.minecraft)),
            other => other,
        })?;
        if !jar.starts_with(b"PK") {
            return Err(Error::Invalid("le lanceur Fabric reçu n'est pas un jar".into()));
        }
        write_atomic(&req.dir.join("fabric-server-launch.jar"), &jar).await?;
        // Le jar vanilla (vérifié, mis en cache) est donné au lanceur : il n'a rien à télécharger lui-même.
        say("Téléchargement du serveur Minecraft…");
        self.place_vanilla_jar(server_dl, req, "server.jar").await?;
        tokio::fs::write(req.dir.join("fabric-server-launcher.properties"), "serverJar=server.jar\n").await?;
        Ok((
            vec!["-jar".into(), "fabric-server-launch.jar".into(), "nogui".into()],
            vec!["fabric-server-launch.jar".into(), "server.jar".into()],
        ))
    }

    async fn install_quilt(
        &self,
        req: &InstallRequest,
        loader_version: &str,
        java: &Path,
        say: &dyn Fn(&str),
    ) -> Result<(Vec<String>, Vec<String>)> {
        #[derive(Deserialize)]
        struct Inst {
            version: String,
        }
        check_token("version du loader", loader_version)?;
        say("Recherche de l'installeur Quilt…");
        let url = format!("{}/v3/versions/installer", self.sources.quilt_meta_url.trim_end_matches('/'));
        let list: Vec<Inst> = serde_json::from_slice(&get_limited(&self.http, &url, LIST_MAX as u64).await?)
            .map_err(|e| Error::Network(format!("liste des installeurs Quilt invalide : {e}")))?;
        let installer = list
            .iter()
            .find(|i| !i.version.contains('-'))
            .or(list.first())
            .ok_or_else(|| Error::NotFound("installeur Quilt".into()))?;
        check_token("version de l'installeur Quilt", &installer.version)?;
        // L'adresse est reconstruite (pas reprise de la réponse de l'API) : elle ne peut viser que ce Maven.
        let v = &installer.version;
        let base = self.sources.quilt_maven_url.trim_end_matches('/');
        let jar_url = format!("{base}/org/quiltmc/quilt-installer/{v}/quilt-installer-{v}.jar");
        say("Téléchargement de l'installeur Quilt…");
        let installer_jar = self.download_installer_jar(&jar_url, req).await?;
        say("Installation du serveur Quilt…");
        let dir_arg = format!("--install-dir={}", req.dir.display());
        let args = [
            "-jar".to_string(),
            installer_jar.display().to_string(),
            "install".into(),
            "server".into(),
            req.minecraft.clone(),
            loader_version.into(),
            "--download-server".into(),
            dir_arg,
        ];
        let res = run_installer(java, &args, &req.dir).await;
        let _ = tokio::fs::remove_file(&installer_jar).await;
        res?;
        let launch = "quilt-server-launch.jar";
        if !req.dir.join(launch).is_file() {
            return Err(Error::Other("l'installeur Quilt n'a pas créé quilt-server-launch.jar".into()));
        }
        Ok((vec!["-jar".into(), launch.into(), "nogui".into()], vec![launch.into()]))
    }

    /// Télécharge un installeur Maven avec son `.sha1` dans `<dir>/.installateur/`, et rend son chemin.
    async fn download_installer_jar(&self, url: &str, req: &InstallRequest) -> Result<PathBuf> {
        let bytes = get_limited(&self.http, url, INSTALLER_JAR_MAX).await?;
        let sha = get_limited(&self.http, &format!("{url}.sha1"), 4096).await?;
        let expected = String::from_utf8_lossy(&sha).split_whitespace().next().unwrap_or("").to_lowercase();
        let actual = sha1_hex(&bytes);
        if expected.is_empty() || expected != actual {
            return Err(Error::Integrity { expected, actual });
        }
        let dir = req.dir.join(".installateur");
        tokio::fs::create_dir_all(&dir).await?;
        let path = dir.join("installer.jar");
        write_atomic(&path, &bytes).await?;
        Ok(path)
    }

    async fn install_forge_like(
        &self,
        req: &InstallRequest,
        loader_version: &str,
        java: &Path,
        say: &dyn Fn(&str),
    ) -> Result<(Vec<String>, Vec<String>)> {
        check_token("version du loader", loader_version)?;
        let dir = req.dir.join(".installateur");
        tokio::fs::create_dir_all(&dir).await?;
        let installer = dir.join("installer.jar");
        say("Téléchargement de l'installeur…");
        match req.loader.loader {
            Loader::Forge => ForgeClient::new().download_installer(&req.minecraft, loader_version, &installer).await?,
            _ => NeoForgeClient::new().download_installer(loader_version, &installer).await?,
        }
        say("Installation du serveur (quelques minutes)…");
        let args = ["-jar".to_string(), installer.display().to_string(), "--installServer".into()];
        let res = run_installer(java, &args, &req.dir).await;
        let _ = tokio::fs::remove_dir_all(&dir).await;
        let _ = tokio::fs::remove_file(req.dir.join("installer.jar.log")).await;
        res?;
        let dir = req.dir.clone();
        let (loader, mc, ver) = (req.loader.loader, req.minecraft.clone(), loader_version.to_string());
        let found = tokio::task::spawn_blocking(move || detect_forge_launch(&dir, loader, &mc, &ver))
            .await
            .map_err(|e| Error::Other(e.to_string()))?;
        found.ok_or_else(|| Error::Other("l'installeur n'a produit aucun lanceur de serveur reconnu".into()))
    }
}
