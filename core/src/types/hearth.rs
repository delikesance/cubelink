//! Types des groupes Hearth (cartes, membres, versions, réglages).

use serde::{Deserialize, Serialize};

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
