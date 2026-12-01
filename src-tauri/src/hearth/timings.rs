//! Délais, seuils et mode d'arrêt du serveur de groupe.

use super::*;

/// Erreur renvoyée par `hearth_play` quand l'EULA de Minecraft n'a pas encore été acceptée (l'écran la propose).
pub const EULA_REQUIRED: &str = "eula_required";
/// Préfixe de l'erreur de `hearth_play` quand la dernière version est connue (en-tête) mais que personne de joignable n'en
/// a le contenu. Format : `head_unavailable|<n° de la tête>|<n° de la dernière version complète, ou vide>|<nom de l'auteur>`.
/// L'écran propose « Attendre » et, s'il y a une version complète, « Jouer depuis la n° N ».
pub const HEAD_UNAVAILABLE: &str = "head_unavailable";
/// Préfixe de l'erreur des commandes qui démarrent le serveur (`hearth_play`, `hearth_unclean_choice`,
/// `hearth_play_from_previous`) quand héberger sans la majorité du groupe demande une confirmation explicite (docs/hearth.md
/// § 1). Formats : `confirm_host|alone|<noms hors ligne séparés par ;>` (aucun autre membre joignable) et
/// `confirm_host|best_effort|<accusés>|<membres>|<nécessaires>` (des membres joignables, mais sans majorité). L'écran pose la
/// question ; « Héberger quand même » appelle `hearth_confirm_host` puis relance la commande.
pub const CONFIRM_HOST: &str = "confirm_host";
/// Message de `fetch_version` quand aucun membre n'est en ligne pour fournir le monde.
pub(super) const NO_MEMBER_ONLINE: &str = "aucun membre du groupe n'est joignable pour récupérer le monde";
/// Délai entre deux sondes des membres.
pub const PROBE_INTERVAL: Duration = Duration::from_secs(60);
/// Délai d'une sonde d'un membre.
pub(super) const PROBE_TIMEOUT: Duration = Duration::from_secs(8);
/// Délai de la connexion et du `Hello` d'une ronde de sondage (par membre, en parallèle).
pub const ROUND_HELLO_TIMEOUT: Duration = Duration::from_secs(4);
/// Attente du bail d'un concurrent après un `ClaimConflict` sur un claim (il annonce son bail `Starting`).
pub(super) const CLAIM_YIELD_WAIT: Duration = Duration::from_secs(12);
/// Durée de validité d'une confirmation explicite d'héberger sans la majorité du groupe (`hearth_confirm_host`).
pub(super) const HOST_CONFIRM_WINDOW: Duration = Duration::from_secs(120);
/// Période des points de reprise pendant une partie.
pub const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(10 * 60);
/// Un serveur sans joueur pendant ce temps s'arrête, même avec « Garder le serveur ouvert » (docs/hearth.md § 7.3).
pub const IDLE_STOP: Duration = Duration::from_secs(30 * 60);
/// Période de la surveillance du serveur vide.
pub const IDLE_POLL: Duration = Duration::from_secs(30);

/// Délais de la partie hébergée (injectables : les tests les raccourcissent).
#[derive(Debug, Clone, Copy)]
pub struct Timings {
    pub checkpoint: Duration,
    pub idle_stop: Duration,
    pub idle_poll: Duration,
    /// Connexion et `Hello` d'une ronde de sondage, par membre ([`ROUND_HELLO_TIMEOUT`] en production).
    pub round_hello: Duration,
    /// Connexion et réponse d'un membre à un `LeaseClaim` ([`CLAIM_TIMEOUT`] en production).
    pub claim: Duration,
    /// Connexion et visite d'un membre par [`HearthRuntime::broadcast`] (`PROBE_TIMEOUT` en production).
    pub broadcast: Duration,
}

impl Default for Timings {
    fn default() -> Self {
        Self {
            checkpoint: CHECKPOINT_INTERVAL,
            idle_stop: IDLE_STOP,
            idle_poll: IDLE_POLL,
            round_hello: ROUND_HELLO_TIMEOUT,
            claim: CLAIM_TIMEOUT,
            broadcast: PROBE_TIMEOUT,
        }
    }
}

/// Protège une collection du ramasse-miettes des versions tant qu'il est en vie (restauration en cours).
pub(super) struct GcHold<'a> {
    pub(super) rt: &'a HearthRuntime,
    pub(super) collection: [u8; 32],
}

impl<'a> GcHold<'a> {
    pub(super) fn new(rt: &'a HearthRuntime, collection: [u8; 32]) -> Self {
        *lock(&rt.gc_hold).entry(collection).or_insert(0) += 1;
        Self { rt, collection }
    }
}

impl Drop for GcHold<'_> {
    fn drop(&mut self) {
        let mut h = lock(&self.rt.gc_hold);
        if let Some(n) = h.get_mut(&self.collection) {
            *n -= 1;
            if *n == 0 {
                h.remove(&self.collection);
            }
        }
    }
}

/// Jours sans nouvelles avant de pouvoir continuer sans un membre.
pub const CONTINUE_AFTER_DAYS: u32 = 7;
/// Versions plus jeunes que cela sont gardées par le ramasse-miettes des versions.
pub(super) const KEEP_VERSIONS_SECS: u64 = 14 * 24 * 3600;
/// Invitations de groupe en attente au plus.
pub(super) const MAX_PENDING_INVITES: usize = 16;
/// Invitations acceptées d'un même ami en 24 h.
pub(super) const MAX_INVITES_PER_FRIEND_PER_DAY: usize = 3;
/// Une invitation en attente expire après 7 jours.
pub(super) const INVITE_TTL_SECS: i64 = 7 * 24 * 3600;
/// Message des commandes refusées quand l'interrupteur est coupé.
pub const HEARTH_DISABLED: &str =
    "Les serveurs de groupe sont désactivés : active « Serveurs de groupe (expérimental) » dans les Réglages.";
/// Délai laissé au serveur d'un groupe oublié pour s'arrêter avant d'être tué.
/// Attente maximale, avant de quitter un groupe, que ma dernière partie soit remise à un membre (une remise prend des minutes).
pub const LEAVE_FLUSH_WAIT: Duration = Duration::from_secs(5 * 60);
pub(super) const LEAVE_FLUSH_POLL: Duration = Duration::from_millis(250);
pub(super) const FORGET_STOP_GRACE: Duration = Duration::from_secs(20);
/// Délai laissé au serveur pour s'arrêter proprement (sauvegarde du monde).
pub(super) const SERVER_STOP_GRACE: Duration = Duration::from_secs(90);
/// Même délai quand la machine s'éteint : Windows laisse quelques secondes avant « Arrêter quand même », systemd 90 s pour
/// tout Cubelink. Passé ce délai, le serveur est tué (le monde peut perdre les dernières minutes : le marqueur de session
/// reste, le prochain « Jouer » met ce monde de côté).
pub(super) const SERVER_STOP_GRACE_SHUTDOWN: Duration = Duration::from_secs(20);
/// Attente maximale de l'annonce de fin de partie aux autres membres quand la machine s'éteint (le réseau tombe vite).
pub(super) const RELEASE_BROADCAST_SHUTDOWN: Duration = Duration::from_secs(8);
/// Annonce faite aux joueurs du serveur quand l'hôte éteint son PC (§ 7.3).
/// Intervalle minimal entre deux mesures de la place prise par un groupe, hors libération et rapatriement.
pub(super) const GROUP_BYTES_EVERY: Duration = Duration::from_secs(60);

pub const SHUTDOWN_ANNOUNCEMENT: &str =
    "L'hôte éteint son PC : la partie s'arrête. Les derniers instants peuvent ne pas être gardés.";

/// Comment un serveur de groupe prend fin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopMode {
    /// Fermeture de Cubelink ou fin de partie : le monde est publié (version `Session`), délais généreux.
    Normal,
    /// Arrêt de la machine ou du processus (fin de session, SIGTERM) : il n'y a pas le temps de hacher ni d'envoyer des
    /// Go. Annonce aux joueurs, `stop` borné, bail relâché avec `Shutdown`, **rien n'est publié** et le marqueur de
    /// session reste : le monde est mis de côté au prochain « Jouer » (§ 7.3, § 7.5).
    Shutdown,
}

/// Raison annoncée aux autres membres. Pur. Un plantage et une perte de bail (`fenced`) gardent leur raison, car ils
/// décrivent ce qui est arrivé au monde ; l'arrêt de la machine ne passe qu'avant la fin normale.
pub(super) fn release_reason(fenced: bool, crash: Option<&CrashInfo>, mode: StopMode) -> ReleaseReason {
    if fenced {
        ReleaseReason::Suspend
    } else if let Some(c) = crash {
        ReleaseReason::Crashed { mod_hint: c.mod_hint.clone() }
    } else if mode == StopMode::Shutdown {
        ReleaseReason::Shutdown
    } else {
        ReleaseReason::Stopped
    }
}
/// Attente maximale du démarrage du serveur d'un autre membre (bail `Starting`).
pub(super) const START_WAIT_MAX: Duration = Duration::from_secs(15 * 60);
/// Pas d'observation de ce démarrage.
pub(super) const START_WAIT_POLL: Duration = Duration::from_secs(2);
