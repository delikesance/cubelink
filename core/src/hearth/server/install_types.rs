//! Types de l'installation : sources, demande, résultat.

use super::*;

pub(super) const RECORD_FILE: &str = ".cubelink-server.json";
pub(super) const VERSION_JSON_MAX: usize = 4 << 20;
pub(super) const LIST_MAX: usize = 4 << 20;
pub(super) const SERVER_JAR_MAX: u64 = 256 << 20;
pub(super) const LAUNCHER_JAR_MAX: u64 = 128 << 20;
pub(super) const INSTALLER_JAR_MAX: u64 = 128 << 20;
pub(super) const INSTALLER_TIMEOUT: Duration = Duration::from_secs(20 * 60);
pub(super) const QUILT_MAVEN_URL: &str = "https://maven.quiltmc.org/repository/release";

/// Adresses des services utilisés à l'installation (remplaçables dans les tests).
#[derive(Debug, Clone)]
pub struct ServerSources {
    pub manifest_url: String,
    pub fabric_meta_url: String,
    pub quilt_meta_url: String,
    pub quilt_maven_url: String,
}

impl Default for ServerSources {
    fn default() -> Self {
        Self {
            manifest_url: DEFAULT_MANIFEST_URL.into(),
            fabric_meta_url: crate::loader::fabric::DEFAULT_META_URL.into(),
            quilt_meta_url: crate::loader::quilt::DEFAULT_META_URL.into(),
            quilt_maven_url: QUILT_MAVEN_URL.into(),
        }
    }
}

/// Ce qu'il faut installer et où.
#[derive(Clone)]
pub struct InstallRequest {
    /// Dossier du serveur (`hearth/<groupe>/server`).
    pub dir: PathBuf,
    pub minecraft: String,
    /// Version du loader vide : la plus récente stable (recommandée pour Forge).
    pub loader: LoaderSpec,
    /// Dossier des Java du launcher (recherche et installation).
    pub java_root: PathBuf,
    /// Java imposé par l'utilisateur, au lieu de la recherche.
    pub java_override: Option<PathBuf>,
    /// Dossier où garder les jars serveur Mojang téléchargés (nommés par leur SHA-1) ; `None` : pas de cache.
    pub jar_cache: Option<PathBuf>,
    /// Étapes en cours, en français, pour l'affichage.
    pub progress: Option<LineSink>,
}

/// Serveur installé : de quoi le lancer. Enregistré dans `<dir>/.cubelink-server.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledServer {
    pub dir: PathBuf,
    /// `<loader>-<minecraft>-<version>` : une autre clé réinstalle.
    pub key: String,
    pub minecraft: String,
    /// Version exacte du loader (résolue).
    pub loader_version: String,
    /// Version majeure de Java requise.
    pub java_major: u32,
    /// Arguments Java après les options de mémoire, relatifs à `dir` (ex. `-jar server.jar nogui`).
    pub args: Vec<String>,
    /// Fichiers (relatifs à `dir`) qui doivent exister pour que l'installation soit valide.
    pub required_files: Vec<String>,
}

pub(super) fn loader_name(l: Loader) -> &'static str {
    match l {
        Loader::Vanilla => "vanilla",
        Loader::Fabric => "fabric",
        Loader::Quilt => "quilt",
        Loader::NeoForge => "neoforge",
        Loader::Forge => "forge",
    }
}

/// Jeton sûr pour un chemin d'URL ou un argument : lettres, chiffres, `. - _ +`.
pub(super) fn check_token(what: &str, s: &str) -> Result<()> {
    if s.is_empty()
        || s.len() > 64
        || !s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+'))
    {
        return Err(Error::Invalid(format!("{what} invalide « {s} »")));
    }
    Ok(())
}

/// Un message d'avancement affichable, ou une ligne de journal.
pub type LineSink = Arc<dyn Fn(&str) + Send + Sync>;

#[derive(Deserialize)]
pub(super) struct ServerVersionJson {
    pub(super) downloads: ServerDownloads,
    #[serde(default, rename = "javaVersion")]
    pub(super) java_version: Option<JavaVersion>,
}

#[derive(Deserialize)]
pub(super) struct ServerDownloads {
    #[serde(default)]
    pub(super) server: Option<DownloadInfo>,
}

/// Installe des serveurs dédiés.
pub struct ServerInstaller {
    pub(super) http: reqwest::Client,
    pub(super) sources: ServerSources,
}

impl Default for ServerInstaller {
    fn default() -> Self {
        Self::new()
    }
}
