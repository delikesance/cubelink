//! Types partagés entre `core`, `p2p` et `src-tauri`. Propriété : team lead.
//! Les agents ne modifient pas ce fichier : ils demandent un changement au team lead.

use serde::{Deserialize, Serialize};

/// Erreur commune. Les variantes sont volontairement larges ; chaque module ajoute du contexte via `Other`.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("réseau : {0}")]
    Network(String),
    #[error("intégrité : hash attendu {expected}, obtenu {actual}")]
    Integrity { expected: String, actual: String },
    #[error("authentification : {0}")]
    Auth(String),
    #[error("introuvable : {0}")]
    NotFound(String),
    #[error("entrée invalide : {0}")]
    Invalid(String),
    #[error("annulé")]
    Cancelled,
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Hash SHA-256 en hexadécimal minuscule (64 caractères). C'est le hash du manifeste.
pub type Sha256Hex = String;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum Loader {
    Vanilla,
    NeoForge,
    Fabric,
    Quilt,
    Forge,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct LoaderSpec {
    pub loader: Loader,
    /// Version exacte du loader (ex. "21.1.77"). Vide pour Vanilla.
    pub version: String,
}

/// Profil de jeu. `Offline` sert aux tests E2E (drapeau de test, absent de l'interface publique).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Profile {
    Online { name: String, uuid: String },
    Offline { name: String, uuid: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct Instance {
    pub id: String,
    pub name: String,
    pub minecraft: String,
    pub loader: LoaderSpec,
    pub ram_mb: u32,
    pub mod_count: u32,
    /// Java propre à l'instance (surcharge le réglage global). `None` : réglage global.
    #[serde(default)]
    pub java_path: Option<String>,
    /// Arguments JVM supplémentaires, séparés par des espaces.
    #[serde(default)]
    pub jvm_args: String,
    /// Commande d'enrobage (Linux) : programme et arguments placés devant Java, séparés par des espaces
    /// (ex. `gamemoderun`, `mangohud`, `prime-run`). Vide : Java est lancé directement. Ignorée sous Windows.
    #[serde(default)]
    pub wrapper: String,
    /// Illustrations du modpack (icône, captures, couleur). Absent des anciens `instance.json`.
    #[serde(default)]
    pub art: Option<InstanceArt>,
    /// Origine du modpack (projet et version du catalogue). Absent des anciens `instance.json`, des
    /// instances créées à la main et des packs importés à la main que le catalogue ne reconnaît pas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<PackOrigin>,
}

/// Projet et version d'un modpack du catalogue, enregistrés à l'installation. Sert à retrouver
/// l'illustration exacte (sans recherche par nom) et, plus tard, à proposer les mises à jour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct PackOrigin {
    /// "curseforge" ou "modrinth".
    pub source: String,
    pub project_id: String,
    /// Identifiant de version du catalogue (Modrinth : id de version ; CurseForge : id de fichier).
    pub version_id: String,
}

/// Illustrations d'une instance. Les fichiers sont dans `<dossier de l'instance>/art/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct InstanceArt {
    /// "curseforge", "modrinth" ou "custom".
    pub source: String,
    pub project_id: String,
    pub title: String,
    pub author: String,
    pub summary: String,
    /// "#rrggbb" en minuscules.
    #[serde(default)]
    pub color: Option<String>,
    /// Nom de fichier dans `art/`.
    #[serde(default)]
    pub icon: Option<String>,
    /// Noms de fichiers dans `art/`, la capture « featured » en premier (6 au plus).
    #[serde(default)]
    pub screenshots: Vec<String>,
    #[serde(default)]
    pub page_url: Option<String>,
}

/// Un fichier du manifeste hôte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct ManifestFile {
    /// Chemin relatif dans l'instance, avec `/` (ex. "mods/create.jar").
    pub path: String,
    pub size: u64,
    pub sha256: Sha256Hex,
    /// SHA-1 (40 hex minuscules), propre aux jars de `mods/`. REVENDICATION de l'hôte, vérifiée
    /// par l'invité à la réception ; sert à interroger Modrinth avant téléchargement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha1: Option<String>,
    /// Empreinte CurseForge (murmur2) des jars de `mods/`. REVENDICATION de l'hôte, vérifiée à la réception ;
    /// sert à reconnaître avant téléchargement les mods publiés sur CurseForge et absents de Modrinth.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cf_fingerprint: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct Manifest {
    pub name: String,
    pub minecraft: String,
    pub loader: LoaderSpec,
    pub java_major: u32,
    pub files: Vec<ManifestFile>,
}

/// Code ami (`mcl2-…`) : chaîne opaque. Le format est défini par `p2p::friend_code` (tâche N3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct FriendCode(pub String);

/// Code de vérification : 4 groupes de 4 caractères hexadécimaux majuscules (ex. "3F9A · C21B · 77D0 · 5E14").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct VerifyCode(pub String);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum TrustLevel {
    Ask,
    Always,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct Friend {
    /// Clé publique ed25519, hex.
    pub public_key: String,
    /// Pseudo Minecraft déclaré (non vérifié).
    pub name: String,
    pub trust: TrustLevel,
    pub added_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct FriendRequest {
    pub public_key: String,
    pub name: String,
    pub verify_code: VerifyCode,
    pub received_at: i64,
}

/// Invitation reçue d'un ami à rejoindre son monde (file en mémoire, jamais persistée).
/// Dates en secondes depuis l'epoch Unix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct Invite {
    pub id: String,
    pub public_key: String,
    pub name: String,
    pub world_name: String,
    pub minecraft: String,
    pub received_at: i64,
    pub expires_at: i64,
    /// Modpack (instance) de l'ami, si son launcher l'envoie.
    #[serde(default)]
    pub pack: Option<String>,
    /// Icône du monde (`data:image/png;base64,…`), contrôlée à la réception.
    #[serde(default)]
    pub world_icon: Option<String>,
}

// ---------- Hearth : serveurs de groupe (docs/hearth.md, docs/contrats.md) ----------

/// État visible d'un serveur de groupe (carte de l'accueil).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum HearthStateKind {
    /// Personne ne joue.
    Idle,
    /// Un autre membre héberge : on peut le rejoindre.
    Hosted,
    /// Le monde se met à jour sur ce PC (`progress` en pour cent).
    Syncing,
    /// Aucun membre joignable : le jeu hors ligne est interdit sur un serveur de groupe.
    Blocked,
    /// La partie d'un membre ne s'est pas terminée proprement : le groupe choisit.
    Unclean,
    /// Deux versions du monde existent : le groupe en choisit une.
    Fork,
    /// Lancement en cours (`step`, `step_index`).
    Launching,
    /// Ce PC héberge le serveur.
    Hosting,
    /// Le modpack du groupe n'est pas installé sur ce PC.
    PackMissing,
}

/// Un membre d'un groupe, tel que l'interface l'affiche.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct HearthMemberLite {
    pub public_key: String,
    pub name: String,
    pub online: bool,
}

/// Partie mal terminée : qui, et jusqu'où on peut reprendre.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct HearthUnclean {
    pub holder: HearthMemberLite,
    /// Date (secondes Unix) de son dernier point de reprise connu de nous ; `None` : aucun.
    pub checkpoint_at: Option<i64>,
}

/// Dernier plantage du serveur d'un groupe : qui l'hébergeait et le mod probablement en cause.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct HearthCrash {
    pub host: HearthMemberLite,
    /// Le serveur qui a planté était le mien (sur ce PC).
    pub mine: bool,
    /// Mod probable d'après la fin de la sortie du serveur ; `None` : cause inconnue.
    pub mod_hint: Option<String>,
}

/// Carte d'un serveur de groupe sur l'accueil (événement `hearth://state`, commande `hearth_list`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct HearthCard {
    /// Identifiant du groupe (32 caractères hexadécimaux).
    pub id: String,
    pub name: String,
    pub minecraft: String,
    pub loader: String,
    pub state: HearthStateKind,
    /// Titulaire du bail (état `hosted` ou `hosting`).
    pub host: Option<HearthMemberLite>,
    /// Joueurs connectés au serveur (nous compris quand c'est notre serveur).
    pub players: u32,
    /// Avancement de la mise à jour du monde, en pour cent (état `syncing`).
    pub progress: Option<u8>,
    /// Étape du lancement (état `launching`) : libellé et rang (0 à `step_count - 1`).
    pub step: Option<String>,
    pub step_index: Option<u8>,
    pub step_count: u8,
    pub unclean: Option<HearthUnclean>,
    /// Membres en ligne autres que nous.
    pub members_online: Vec<HearthMemberLite>,
    pub members_total: u32,
    pub is_creator: bool,
    /// Le modpack du groupe est installé ici (on peut héberger).
    pub can_host: bool,
    /// Instance locale du modpack du groupe.
    pub instance_id: Option<String>,
    /// Numéro de la version du monde la plus récente connue.
    pub version: Option<u64>,
    /// Fins de partie non publiées, mises de côté sur ce PC (`HearthDetail::orphans`) : l'hôte n'a pas encore choisi.
    pub orphans: u32,
    /// Le serveur a planté à la fin de la dernière partie (`None` tant qu'un nouveau serveur n'a pas été lancé).
    pub crash: Option<HearthCrash>,
    /// Le modpack de l'instance liée contient Simple Voice Chat : le serveur ne le charge pas (le tunnel ne transporte
    /// pas l'UDP), la voix ne fonctionnera pas. Repéré sur les noms de jars de l'instance, sans les ouvrir.
    #[serde(default)]
    pub voice_unsupported: bool,
}

/// Invitation à un groupe reçue d'un ami (événement `hearth://invites`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct HearthInvite {
    pub group_id: String,
    pub name: String,
    pub from: HearthMemberLite,
    pub members: u32,
    pub minecraft: String,
    pub loader: String,
    pub received_at: i64,
}

/// Monde d'une instance, proposé à la création d'un groupe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct HearthWorld {
    pub name: String,
    pub size_bytes: u64,
}

/// Membre sur la page du serveur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct HearthMember {
    pub public_key: String,
    pub name: String,
    pub online: bool,
    pub is_me: bool,
    pub is_creator: bool,
    /// `ok` (a la version la plus récente), `behind` (en retard), `unknown` (pas encore sondé).
    pub sync: String,
    /// Numéro de la version la plus récente qu'il dit avoir.
    pub version: Option<u64>,
    /// Jours depuis qu'on l'a vu en ligne (`None` : jamais vu, ou en ligne).
    pub unseen_days: Option<u32>,
}

/// Version du monde (historique).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct HearthVersion {
    pub id: String,
    pub number: u64,
    /// `session`, `checkpoint` ou `restore`.
    pub kind: String,
    pub author: String,
    pub author_name: String,
    pub created_at: i64,
    pub played_secs: u64,
    pub total_size: u64,
    pub is_head: bool,
    /// Branche mise de côté (époque révolue) : restaurable, jamais tête.
    pub side_branch: bool,
    /// Le monde de cette version est en entier sur ce PC : « Restaurer » marche sans réseau. `false` : son contenu a été
    /// libéré (vieille version) ou n'a jamais été reçu, l'historique ne garde alors que l'en-tête.
    pub available: bool,
}

/// Résultat de « Exporter en monde solo » (`hearth_export_solo`, docs/hearth.md § 8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct HearthExport {
    /// Nom du dossier créé dans `saves/` de l'instance (aussi le nom du monde dans la liste du jeu).
    pub world_name: String,
    /// Numéro de la version exportée.
    pub version_number: u64,
    /// La dernière version n'était pas complète sur ce PC : c'est la dernière version complète qui a été exportée.
    pub fallback: bool,
    /// Ton joueur (position, inventaire) a été remis dans le monde ; sinon tu apparais au point de départ.
    pub has_player: bool,
}

/// Décision du groupe en attente de votes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct HearthProposal {
    pub id: String,
    /// `continue_without`, `add_member`, `remove_member`, `pack_update` ou `leave`.
    pub kind: String,
    pub subject: Option<HearthMemberLite>,
    pub approvals: u32,
    pub needed: u32,
    pub i_voted: bool,
    pub can_vote: bool,
}

/// Bannière « X avait la version la plus récente et n'est pas revenu depuis N jours ».
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct HearthBlocker {
    pub member: HearthMemberLite,
    pub days: u32,
}

/// Une des deux versions d'une fourche.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct HearthBranch {
    pub version_id: String,
    pub number: u64,
    pub author_name: String,
    pub created_at: i64,
    pub played_secs: u64,
    pub total_size: u64,
}

/// Fin de partie non publiée (plantage, arrêt de Cubelink, fermeture trop longue), mise de côté sur ce PC. Jamais annoncée
/// aux autres membres : l'hôte la publie ou la supprime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct HearthOrphan {
    pub id: String,
    /// Dernière écriture du monde (secondes Unix).
    pub at: i64,
    /// Temps de jeu approximatif de cette partie.
    pub played_secs: u64,
    /// Numéro de la version dont la partie était partie (point de reprise le plus récent), si connue.
    pub base_number: Option<u64>,
    pub size_bytes: u64,
}

/// Réglages d'un groupe pour ce PC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct HearthSettings {
    /// Garder le serveur ouvert quand mon jeu se ferme.
    pub keep_background: bool,
    /// Place prise par le groupe sur ce disque (octets).
    pub disk_bytes: u64,
    /// Versions en attente d'envoi chez les autres membres.
    pub outbox_pending: u32,
    /// Phrase prête à afficher quand ma dernière partie a été refusée pour de bon par les amis (trop grosse d'un coup,
    /// #99) ; elle reste chez moi et sera tirée quand un ami clique sur Jouer. `None` sinon.
    pub outbox_failed: Option<String>,
    /// Nom de l'instance locale du modpack.
    pub instance_name: Option<String>,
}

/// Page du serveur (commande `hearth_detail`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct HearthDetail {
    pub card: HearthCard,
    pub members: Vec<HearthMember>,
    pub versions: Vec<HearthVersion>,
    pub proposals: Vec<HearthProposal>,
    pub blocker: Option<HearthBlocker>,
    pub fork: Vec<HearthBranch>,
    /// Fins de partie non publiées, de la plus récente à la plus ancienne.
    pub orphans: Vec<HearthOrphan>,
    pub settings: HearthSettings,
}

/// Événement `hearth://handover` : l'hôte vient d'arrêter le serveur pendant que nous jouions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct HearthHandover {
    pub group_id: String,
    pub name: String,
    pub from_name: String,
}

/// Événement `hearth://ram_warning` : même après réduction de la mémoire du serveur, jeu et serveur occupent plus de 85 % de la mémoire du PC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct HearthRamWarning {
    pub group_id: String,
    pub name: String,
    /// Phrase en langage courant, prête à afficher.
    pub message: String,
}

/// Événement `hearth://host_prompt` : notre jeu s'est fermé alors que d'autres joueurs sont encore sur notre serveur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct HearthHostPrompt {
    pub group_id: String,
    pub name: String,
    pub players: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum Presence {
    Online,
    Offline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum TransferPhase {
    Preparing,
    Receiving,
    Verifying,
    Launching,
    Paused,
    Failed,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct TransferProgress {
    pub phase: TransferPhase,
    pub files_done: u32,
    pub files_total: u32,
    pub bytes_done: u64,
    pub bytes_total: u64,
    /// Octets par seconde, 0 si inconnu.
    pub speed_bps: u64,
    /// Message d'échec (phase `failed`), en français.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Paramètres de l'application (écran Paramètres). Forme alignée sur `src/services/types.ts`.
///
/// #55 : les anciens champs `allow_relay`, `relay_only` (relais publics n0) et `discovery` (découverte n0) n'existent
/// plus. Un ancien `settings.json` qui les contient se charge sans erreur (champs inconnus ignorés) et ils
/// disparaissent à la réécriture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct Settings {
    pub language: String,
    /// Mémoire par défaut des instances (Mo). `0` : « Automatique », calculée au lancement selon le PC et le nombre de
    /// mods (`instance::auto_ram_mb`). Valeur par défaut : `0`.
    pub default_ram_mb: u32,
    pub java_path: Option<String>,
    pub trust_default: TrustLevel,
    pub close_on_launch: bool,
    /// Réglage du design : envoyer des mods à mes amis.
    pub share_mods: bool,
    /// Ouvrir automatiquement mon monde solo au réseau local (agent Java Cubelink, instances `Own`) pour que mes
    /// amis puissent le rejoindre sans manipulation. `true` par défaut (fichiers de réglages anciens : `true`).
    #[serde(default = "default_lan_auto")]
    pub lan_auto: bool,
    /// Panneau superposé au jeu (amis, invitations) ouvert par un raccourci global. `true` par défaut.
    #[serde(default = "default_overlay_enabled")]
    pub overlay_enabled: bool,
    /// Raccourci global du panneau (format du plugin global-shortcut, p. ex. `Ctrl+Shift+C`).
    #[serde(default = "default_overlay_hotkey")]
    pub overlay_hotkey: String,
    /// Jeu intégré (Windows) : le jeu s'affiche dans la fenêtre du launcher. Lu au lancement du jeu : un jeu déjà
    /// ouvert n'est pas touché. `true` par défaut (fichiers de réglages anciens : `true`).
    #[serde(default = "default_embedded_game")]
    pub embedded_game: bool,
    /// Inviter automatiquement tous mes amis en ligne quand mon monde s'ouvre (voir docs/hearth.md § 2). `false` par
    /// défaut : seuls les amis invités un par un, ou dont la demande à rejoindre est acceptée, peuvent entrer.
    #[serde(default)]
    pub open_to_all_friends: bool,
    /// Lancer Cubelink (en fond, sans fenêtre) à l'ouverture de session, pour rester joignable par ses amis.
    /// `true` par défaut (fichiers de réglages anciens : `true`).
    #[serde(default = "default_start_with_os")]
    pub start_with_os: bool,
    /// Interne : vrai une fois la migration « 4096 Mo (ancienne valeur d'usine) devient Automatique » faite. Absent des
    /// anciens fichiers (`false`) ; le front ne le modifie pas (`settings_set` garde la valeur actuelle).
    #[serde(default)]
    pub ram_auto_migrated: bool,
}

pub const DEFAULT_OVERLAY_HOTKEY: &str = "Ctrl+Shift+C";

fn default_overlay_enabled() -> bool {
    true
}

fn default_overlay_hotkey() -> String {
    DEFAULT_OVERLAY_HOTKEY.to_string()
}

fn default_lan_auto() -> bool {
    true
}

fn default_embedded_game() -> bool {
    true
}

fn default_start_with_os() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anciens_reglages_sans_overlay_prennent_les_defauts() {
        let old = r#"{"language":"fr","default_ram_mb":4096,"java_path":null,"trust_default":"ask","allow_relay":true,"close_on_launch":false,"relay_only":false,"share_mods":true}"#;
        let s: Settings = serde_json::from_str(old).unwrap();
        assert!(s.overlay_enabled);
        assert!(!s.open_to_all_friends, "anciens réglages : pas d'invitation automatique de tous les amis");
        assert_eq!(s.overlay_hotkey, "Ctrl+Shift+C");
        assert!(s.lan_auto);
        assert!(s.embedded_game);
        assert!(s.start_with_os);
        assert!(!s.ram_auto_migrated, "ancien fichier : la migration de la mémoire reste à faire");
        assert_eq!(s.default_ram_mb, 4096, "la valeur lue n'est pas touchée par la désérialisation");
    }

    /// #55 : les réglages `discovery`, `allow_relay` et `relay_only` (n0) n'existent plus ; un ancien fichier qui les
    /// contient se charge sans erreur et ils disparaissent à la réécriture.
    #[test]
    fn anciens_reglages_n0_sont_ignores_puis_supprimes() {
        let old = r#"{"language":"fr","default_ram_mb":4096,"java_path":null,"trust_default":"ask","allow_relay":true,"close_on_launch":false,"relay_only":true,"share_mods":true,"discovery":true}"#;
        let s: Settings = serde_json::from_str(old).unwrap();
        let rewritten = serde_json::to_string(&s).unwrap();
        for k in ["discovery", "allow_relay", "relay_only"] {
            assert!(!rewritten.contains(k), "{k} : {rewritten}");
        }
    }

    #[test]
    fn manifest_roundtrip() {
        let m = Manifest {
            name: "Create: Aeronautics".into(),
            minecraft: "1.21.1".into(),
            loader: LoaderSpec { loader: Loader::NeoForge, version: "21.1.77".into() },
            java_major: 21,
            files: vec![ManifestFile {
                path: "mods/a.jar".into(),
                size: 1,
                sha256: "0".repeat(64),
                sha1: None,
                cf_fingerprint: None,
            }],
        };
        let s = serde_json::to_string(&m).unwrap();
        assert_eq!(serde_json::from_str::<Manifest>(&s).unwrap(), m);
        assert!(s.contains("\"neoforge\""));
    }
}
