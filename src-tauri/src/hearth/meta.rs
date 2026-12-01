//! Persistance locale : métadonnées des groupes, orphelins et marqueur de session.

use super::*;

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub(super) struct GroupMeta {
    /// Instance locale du modpack du groupe.
    #[serde(default)]
    pub(super) instance_id: Option<String>,
    #[serde(default)]
    pub(super) keep_background: bool,
    /// Version dont le monde est déjà matérialisé dans `server/world`.
    #[serde(default)]
    pub(super) materialized: Option<String>,
    /// Dernière fois (secondes Unix) qu'on a vu chaque membre en ligne.
    #[serde(default)]
    pub(super) seen: BTreeMap<String, i64>,
    /// Membres qui n'ont pas encore reçu leur invitation.
    #[serde(default)]
    pub(super) invite_pending: BTreeSet<String>,
    /// Changement de modpack proposé d'ici : (empreinte du manifeste, instance). L'instance liée ne change qu'une fois
    /// `PackUpdate` appliqué à la chaîne.
    #[serde(default)]
    pub(super) pending_pack: Option<(String, String)>,
    /// Fins de partie non publiées, mises de côté dans `server/orphans/<id>/world` (docs/hearth.md § 7.5).
    #[serde(default)]
    pub(super) orphans: Vec<OrphanRecord>,
}

/// Une fin de partie non publiée, mise de côté. Purement locale : jamais signée, jamais annoncée, hors du graphe des versions.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct OrphanRecord {
    /// Nom du dossier sous `server/orphans/` (jamais fourni par l'écran : il le retrouve ici).
    pub(super) id: String,
    /// Dernière écriture du monde (secondes Unix).
    pub(super) at: i64,
    pub(super) played_secs: u64,
    /// Version dont la partie était partie (point de reprise le plus récent) et son numéro.
    #[serde(default)]
    pub(super) base: Option<String>,
    #[serde(default)]
    pub(super) base_number: Option<u64>,
}

/// Marqueur de session (docs/hearth.md § 7.5) : écrit dans `server/.cubelink-session` quand le serveur démarre, retiré
/// quand le monde a été publié. Présent au « Jouer » suivant, il dit que `server/world` contient du jeu qui n'a pas été
/// publié. Hors de `world/` : jamais haché, jamais publié.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct SessionMarker {
    #[serde(default)]
    pub(super) base: Option<String>,
    #[serde(default)]
    pub(super) base_number: Option<u64>,
    #[serde(default)]
    pub(super) started_at: i64,
}

pub(super) const SESSION_MARKER: &str = ".cubelink-session";

/// Dernière écriture (secondes Unix) et taille du contenu de `world` ; `None` s'il n'existe pas ou ne contient aucun fichier.
pub(super) fn world_stats(world: &Path) -> Option<(i64, u64)> {
    let (mut newest, mut bytes, mut files) = (0i64, 0u64, 0u64);
    let mut stack = vec![world.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                stack.push(e.path());
            } else if let Ok(m) = e.metadata() {
                files += 1;
                bytes += m.len();
                let secs = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs() as i64);
                newest = newest.max(secs);
            }
        }
    }
    (files > 0).then_some((newest, bytes))
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct Meta {
    /// Interrupteur de sécurité (docs/hearth.md § 12.1 n° 63) : `false` par défaut, Hearth est inerte.
    #[serde(default)]
    pub(super) hearth_enabled: bool,
    #[serde(default)]
    pub(super) eula_accepted: bool,
    #[serde(default)]
    pub(super) groups: BTreeMap<String, GroupMeta>,
}

/// Écrit `data` dans `path` d'un coup : un fichier temporaire PROPRE À CET APPEL (deux écritures concurrentes ne se
/// partagent jamais le même : sinon la première à renommer fait disparaître le temporaire de l'autre, « fichier
/// introuvable »), puis un remplacement. Le temporaire est supprimé si l'écriture échoue.
pub(super) fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    static SEQ: AtomicU64 = AtomicU64::new(0);
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    let mut name = path.file_name().map(std::ffi::OsStr::to_os_string).unwrap_or_default();
    name.push(format!(".{}-{}.tmp", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    let tmp = path.with_file_name(name);
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    };
    let r = write();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}
