//! État d'exécution : statut des membres, partie en cours, hôte actif.

use super::*;

/// Dernier état connu d'un membre.
#[derive(Debug, Clone, Default)]
pub struct MemberStatus {
    pub online: bool,
    pub op_seq: u64,
    /// Version la plus avancée qu'il dit avoir (parmi celles qu'on connaît).
    pub latest: Option<VersionPoint>,
    /// Les versions qu'il dit pouvoir servir en entier (ses têtes complètes).
    pub announced: Vec<VersionId>,
}

/// Invitation de groupe reçue, en attente de la réponse de l'utilisateur.
pub(super) struct PendingInvite {
    pub(super) from: PeerKey,
    pub(super) ops: Vec<SignedOp>,
    pub(super) key: GroupKey,
    pub(super) state: GroupState,
    pub(super) received_at: i64,
}

/// Où en est le lancement d'un groupe sur ce PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Play {
    Launching { steps: &'static [&'static str], index: u8 },
    Joined { holder: PeerKey },
}

pub const HOST_STEPS: &[&str] = &["Mise à jour du monde", "Démarrage du serveur", "Ouverture du jeu"];
pub const JOIN_STEPS: &[&str] = &["Connexion à l'hôte", "Ouverture du jeu"];

/// Partie hébergée par ce PC.
pub struct ActiveHost {
    pub group: GroupId,
    pub instance_id: String,
    pub server: Arc<dyn RunningServer>,
    pub started: Instant,
    /// Dernière version de la chaîne de cette partie : parent de la suivante.
    pub(super) tip: Mutex<Option<(VersionId, u64)>>,
    pub lease: Mutex<Lease>,
    /// Dernier renouvellement du bail (horloges murale et monotone) : auto-exclusion après veille.
    pub(super) fence: Mutex<HostFence>,
    /// Exclu après une veille : la partie finit comme branche sans bail (`LeaseRelease { Suspend }`).
    pub(super) fenced: AtomicBool,
    pub(super) players: Arc<Mutex<BTreeSet<String>>>,
    /// Quelqu'un est déjà entré sur ce serveur : le monde peut contenir du jeu non publié, même si tout le monde est parti.
    pub(super) ever_joined: Arc<AtomicBool>,
    /// Un joueur est entré depuis le dernier point de reprise (un drapeau, pas un compteur : celui qui entre puis sort entre
    /// deux points compte aussi). Sans joueur depuis le dernier point, le suivant est sauté.
    pub(super) played_since_checkpoint: Arc<AtomicBool>,
    pub(super) tasks: Mutex<Vec<JoinHandle<()>>>,
    pub(super) stopping: AtomicBool,
    /// Le serveur est mort seul avec un code d'erreur (sans arrêt demandé) : le monde n'est pas publié (§ 7.5).
    pub(super) crashed: Mutex<Option<CrashInfo>>,
}

/// Plantage du serveur d'une partie hébergée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashInfo {
    pub code: i32,
    /// Mod probablement en cause, d'après la fin de la sortie du serveur.
    pub mod_hint: Option<String>,
}

/// Nombre de lignes de la sortie du serveur lues pour trouver le mod en cause d'un plantage.
pub(super) const CRASH_TAIL_LINES: usize = 1000;
/// Longueur maximale du mod probable gardé ou affiché (il vient aussi d'un autre membre).
pub(super) const MOD_HINT_MAX: usize = 120;

impl ActiveHost {
    pub fn players(&self) -> u32 {
        lock(&self.players).len() as u32
    }
    pub fn port(&self) -> u16 {
        self.server.port()
    }
}

/// Joueur qui entre ou sort, d'après une ligne de la sortie du serveur. Seul un message de journal compte (jamais une
/// ligne de chat : `<Pseudo> …`).
pub fn parse_player_event(line: &str) -> Option<(bool, String)> {
    let msg = log_message(line.trim_end());
    let (name, joined) = match msg.strip_suffix(" joined the game") {
        Some(n) => (n, true),
        None => (msg.strip_suffix(" left the game")?, false),
    };
    let ok = (1..=16).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    ok.then(|| (joined, name.to_string()))
}

/// Têtes de la lignée, une par monde distinct. Une fourche se résout par une version `Restore` du monde gardé posée
/// sur chaque tête écartée ; la résolution reste vraie après les parties suivantes (voir
/// `VersionGraph::effective_heads`).
pub fn effective_heads(g: &p2p_lib::hearth::version::VersionGraph, state: &GroupState) -> Vec<SignedVersion> {
    g.effective_heads(state).into_iter().cloned().collect()
}

/// Mémoire des têtes inconnues déjà tentées, par (groupe, pair). Sans elle, une tête qu'on n'arrive pas à rattraper
/// (version d'un ex-membre, évincée, rejetée) relancerait le rattrapage à chaque `Hello` du pair.
#[derive(Default)]
pub(super) struct UnknownMemo {
    pub(super) tried: HashMap<(GroupId, PeerKey), BTreeSet<VersionId>>,
}

impl UnknownMemo {
    /// Borne par pair : au-delà, on repart de zéro plutôt que de grossir sans fin.
    pub(super) const MAX_PER_PEER: usize = 256;

    /// Vrai si `unknown` contient une tête jamais tentée auprès de ce pair (et la note comme tentée). Un ensemble
    /// vide, identique ou plus petit que ce qui a été tenté rend faux.
    pub(super) fn claim(&mut self, key: (GroupId, PeerKey), unknown: &BTreeSet<VersionId>) -> bool {
        if unknown.is_empty() {
            return false;
        }
        let tried = self.tried.entry(key).or_default();
        if unknown.is_subset(tried) {
            return false;
        }
        if tried.len() + unknown.len() > Self::MAX_PER_PEER {
            tried.clear();
        }
        tried.extend(unknown.iter().copied());
        true
    }

    /// Oublie ce pair (hors ligne, rattrapage en échec) : la prochaine tête inconnue sera retentée.
    pub(super) fn forget(&mut self, key: &(GroupId, PeerKey)) {
        self.tried.remove(key);
    }

    /// Oublie tout un groupe (des opérations ont changé qui peut signer : une tête écartée peut devenir valide).
    pub(super) fn forget_group(&mut self, gid: &GroupId) {
        self.tried.retain(|(g, _), _| g != gid);
    }
}
