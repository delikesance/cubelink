//! Erreurs et résultats intermédiaires des opérations du runtime.

use super::*;

/// Pourquoi `propose_inner` échoue : « personne joignable » (cas du départ) ou un message affichable.
#[derive(Debug)]
pub(super) enum ProposeErr {
    Unreachable,
    Msg(String),
}

impl From<String> for ProposeErr {
    fn from(m: String) -> Self {
        ProposeErr::Msg(m)
    }
}

impl std::fmt::Display for ProposeErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProposeErr::Unreachable => f.write_str("Personne du groupe n'a pu être joint : ton départ n'a pas pu leur être annoncé. Réessaie quand un ami est connecté."),
            ProposeErr::Msg(m) => f.write_str(m),
        }
    }
}

/// Échec de `hearth_leave`, avec un code stable pour que l'écran choisisse quoi proposer. Seul `Unreachable` autorise le
/// repli « supprimer quand même ce PC » (après une seconde confirmation), et seuls `OutboxPending` et `OrphanPending` autorisent de rejouer avec
/// `force` (« Quitter quand même », la dernière partie sera perdue pour le groupe) ; jamais une autre erreur.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(tag = "code", content = "message", rename_all = "snake_case")]
pub enum LeaveError {
    /// Je suis le dernier membre : quitter effacerait la seule copie du monde. Rien n'a été touché.
    LastMember,
    /// Aucun autre membre n'a reçu mon départ. Rien n'a été supprimé.
    Unreachable,
    /// Ma dernière partie n'a été remise à aucun membre (file d'envoi non vidée) : la quitter maintenant la perdrait pour le
    /// groupe. Rien n'a été supprimé ; mon serveur est arrêté et la version reste en file. Rejouable, ou avec `force`.
    OutboxPending,
    /// Une fin de partie non publiée est mise de côté sur ce PC : quitter la supprimerait. Rien n'a été supprimé ; rejouable
    /// avec `force` (« Quitter quand même »), ou après l'avoir publiée ou supprimée depuis la page du serveur.
    OrphanPending,
    /// Toute autre erreur (quota, disque, jeu en cours…) : message affichable, rien n'est supprimé par le front.
    Other(String),
}

impl From<String> for LeaveError {
    fn from(m: String) -> Self {
        LeaveError::Other(m)
    }
}

impl std::fmt::Display for LeaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LeaveError::LastMember => {
                f.write_str("Tu es le dernier membre de ce groupe : le quitter effacerait la seule copie du monde.")
            }
            LeaveError::Unreachable => f.write_str(&ProposeErr::Unreachable.to_string()),
            LeaveError::OutboxPending => {
                f.write_str("Ta dernière partie n'a pas encore été envoyée aux autres membres.")
            }
            LeaveError::OrphanPending => {
                f.write_str("Une partie non publiée est gardée de côté sur ce PC : la quitter la supprimerait.")
            }
            LeaveError::Other(m) => f.write_str(m),
        }
    }
}

/// Issue de la première phase de la prise du bail ([`HearthRuntime::begin_starting`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Begin {
    /// Le bail `Starting` est annoncé : on prépare le serveur.
    Hosting,
    /// Un autre membre a la main (bail connu, claim concurrent gagnant, ou départage perdu) : le rejoindre.
    Join(PeerKey),
}

/// Issue d'un tour de renouvellement du bail d'un serveur prêt ([`HearthRuntime::renew_tick`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenewTick {
    Renewed,
    /// Exclu après une veille, rien ne contredit : reprise avec un nouveau `lease_id`.
    Resumed,
    /// Exclu après une veille, un autre bail ou une version plus récente existe : le serveur s'arrête, la session est
    /// publiée comme branche sans bail.
    Fenced,
}

/// Réaction de l'application à la fin d'une partie hébergée (voir `HearthRuntime::set_end_hook`).
pub type EndHook = Arc<dyn Fn(GroupId) -> BoxFut<'static, ()> + Send + Sync>;

/// Ce que `forget_group` laisse à nettoyer après le retrait de l'état en mémoire.
pub(super) struct ForgetTail {
    pub(super) host: Option<Arc<ActiveHost>>,
    pub(super) starting: Option<Arc<StartingHost>>,
    pub(super) collections: HashSet<[u8; 32]>,
}

/// Bail `Starting` d'un hôte et sa tâche de renouvellement.
pub struct StartingHost {
    pub(super) lease: Mutex<Lease>,
    pub(super) task: Mutex<Option<JoinHandle<()>>>,
    pub(super) fence: Mutex<HostFence>,
    /// Exclu après une veille pendant la préparation : un autre bail ou une version plus récente existe.
    pub(super) fenced: AtomicBool,
}
