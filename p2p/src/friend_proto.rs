//! Tâche N7 : protocole d'ajout d'ami à double sens, ALPN `cubelink/friend/1`.
//!
//! Un flux bidirectionnel QUIC par demande, messages à longueur préfixée (u32 BE, 4 Kio max).
//! Chaque message est signé (ed25519) sur `domaine | corps` et vérifié avant tout effet de bord.
//!
//! ```text
//! A -> B  REQUEST (A, B, ts, nom, H(A|nonce_A), jeton) engagement de A + jeton du code ami de B
//! B -> A  COMMIT  (B, A, ts, H_A, H(B|nonce_B))      engagement de B (session = H(H_A|H_B))
//! A -> B  REVEAL  (nonce_A)                          seulement après l'engagement de B
//! B -> A  REVEAL  (nonce_B)                          seulement après vérification de H_A
//! ```
//! Le jeton (16 octets, dans le corps signé) est celui du code ami de B : B le compare à son jeton courant
//! AVANT toute admission (ni quota, ni entrée « vu », ni événement). Absent (ancienne version) ou périmé
//! (code régénéré), B ferme la connexion avec le code applicatif [`TOKEN_REFUSED`] : A affiche alors « ce
//! code ami n'est plus valide ». Un ami déjà accepté n'est pas concerné (contrôlé avant le jeton).
//! Les deux côtés calculent `verify_code(...)`. B range alors la demande (`upsert_request`, sens
//! `In`, aucun ami) et prévient l'UI ; le flux reste ouvert jusqu'à la décision de B :
//! `DECISION` signée (acceptation ou refus). A crée l'ami à la réception d'une acceptation valide ;
//! B le crée dans `accept`. Fermeture du flux par A, ou expiration : la demande est retirée.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use core_lib::types::{Error, Friend, FriendRequest, Result, TrustLevel, VerifyCode};
use ed25519_dalek::Signature;
use iroh::endpoint::{Connection, ConnectionError, RecvStream, SendStream};
use iroh::protocol::{AcceptError, ProtocolHandler, Router};
use iroh::{Endpoint, EndpointAddr, EndpointId};
use rand::Rng;
use sha2::{Digest, Sha256};
use tokio::sync::{oneshot, OwnedSemaphorePermit, Semaphore};

use crate::friend_code;
use crate::friend_crossing::{crossing, Crossing};
use crate::friends_db::{Direction, FriendsDb};
use crate::identity::Identity;
use crate::presence::{observed_addr, AddrSink};

/// Code ami sans aucune adresse IP : ancienne version (relais n0 seul), ou code généré avant que le réseau soit prêt.
use crate::verify_code::verify_code;

/// ALPN du protocole d'ajout d'ami.
pub const ALPN: &[u8] = b"cubelink/friend/1";
/// Taille maximale d'un message (corps + signature), en octets.
pub const MAX_FRAME: usize = 4096;
/// Écart d'horodatage toléré (anti-rejeu), en secondes.
pub const MAX_SKEW_SECS: u64 = 300;

const SIG_LEN: usize = 64;
const HEADER_LEN: usize = 1 + 32 + 32 + 8;
const MAX_NAME_CHARS: usize = 64;
const SIGN_DOMAIN: &[u8] = b"cubelink/friend/sig/v1";
const COMMIT_DOMAIN: &[u8] = b"cubelink/friend/commit/v1";
const SESSION_DOMAIN: &[u8] = b"cubelink/friend/session/v1";
const MAX_SEEN: usize = 4096;

/// REQUEST d'une ancienne version (sans jeton) : décodé seulement pour être refusé proprement.
const K_REQUEST: u8 = 1;
/// REQUEST portant le jeton du code ami.
const K_REQUEST_V2: u8 = 5;
const K_COMMIT: u8 = 2;
const K_REVEAL: u8 = 3;
const K_DECISION: u8 = 4;

/// Code de fermeture applicatif : le jeton du code ami est absent ou périmé.
pub const TOKEN_REFUSED: u32 = 2;
const TOKEN_REFUSED_REASON: &[u8] = b"code ami perime";
/// Code de fermeture applicatif : le demandeur a annulé sa demande (distinct de `TOKEN_REFUSED`).
const CANCELLED: u32 = 3;
/// Code de fermeture applicatif : l'ami nous envoie aussi une demande, c'est la sienne qui est gardée.
const CROSSED: u32 = 4;
const CROSSED_REASON: &[u8] = b"demandes croisees";
/// Pause entre deux tentatives de connexion pendant la composition : doublée à chaque échec, plafonnée.
const DIAL_PAUSE: Duration = Duration::from_secs(2);
const DIAL_PAUSE_MAX: Duration = Duration::from_secs(10);
/// Fréquence à laquelle une tentative en cours vérifie qu'elle n'a pas été annulée.
const DIAL_CHECK: Duration = Duration::from_millis(200);
/// Notre demande cède devant celle de l'ami, envoyée au même moment.
pub const CROSSED_MSG: &str = "Ton ami t'a envoyé sa demande en même temps : elle t'attend dans tes demandes d'ami. Compare le code de vérification, puis accepte-la.";
/// Ami resté injoignable pendant toute la fenêtre de composition.
pub const UNREACHABLE_MSG: &str = "Ton ami est injoignable pour l'instant (hors ligne, ou un pare-feu bloque Cubelink chez lui). Demande-lui de coller ton code et d'envoyer sa demande en même temps que toi : vos deux demandes s'ouvriront le passage.";
/// Message montré à l'utilisateur quand l'hôte refuse notre jeton.
pub const STALE_CODE_MSG: &str = "Ce code ami n'est plus valide : demande à ton ami de te renvoyer son code actuel.";

/// Événements pour l'UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FriendEvent {
    /// Demande reçue et vérifiée (code de vérification calculé), en attente de décision.
    IncomingRequest(FriendRequest),
    /// Notre demande a été acceptée : l'ami est créé.
    Accepted(Friend),
    /// Notre demande a été refusée (clé publique hex du pair).
    Refused(String),
    /// Une demande reçue a été retirée sans décision de l'utilisateur (l'ami a fermé son flux ou le délai
    /// de décision est écoulé) : clé publique hex du demandeur. L'interface retire la carte.
    RequestRemoved(String),
    /// Notre demande envoyée est restée sans réponse (délai écoulé, ou l'autre côté a coupé) : clé publique hex
    /// du pair. Jamais émis après une annulation volontaire.
    Expired(String),
}

pub type EventSink = Arc<dyn Fn(FriendEvent) + Send + Sync>;

/// Limites et délais.
#[derive(Debug, Clone)]
pub struct FriendConfig {
    /// Demandes entrantes simultanées (en cours ou en attente de décision), tous pairs confondus.
    /// Borne les demandes en attente de la décision de l'utilisateur (jusqu'à `decision_ttl`).
    pub max_pending_total: usize,
    /// Demandes acceptées par pair et par fenêtre.
    pub max_requests_per_peer: usize,
    pub rate_window: Duration,
    /// Plafond de demandes stockées dans la base (au-delà : rejet silencieux).
    pub max_stored_requests: usize,
    /// Poignées de main simultanées (CPU). Le créneau n'est tenu que pendant l'échange des messages
    /// (jusqu'au REVEAL), jamais pendant l'attente de la décision : sinon il borne les demandes en attente.
    pub max_concurrent_handshakes: usize,
    /// Délai par message.
    pub io_timeout: Duration,
    /// Durée d'attente de la décision de l'utilisateur.
    pub decision_ttl: Duration,
    /// Durée pendant laquelle une demande recompose un ami injoignable (adresse pas encore trouvée dans la DHT,
    /// pare-feu fermé) : assez pour que l'ami, prévenu, envoie la sienne et que les deux se croisent.
    pub dial_window: Duration,
}

impl Default for FriendConfig {
    fn default() -> Self {
        Self {
            max_pending_total: 64,
            max_requests_per_peer: 3,
            rate_window: Duration::from_secs(3600),
            max_stored_requests: 1000,
            max_concurrent_handshakes: 32,
            io_timeout: Duration::from_secs(15),
            decision_ttl: Duration::from_secs(600),
            dial_window: Duration::from_secs(120),
        }
    }
}

fn net(e: impl fmt::Debug) -> Error {
    Error::Network(format!("{e:?}"))
}

use crate::util::{lock, now_secs};

fn check_name(name: &str) -> Result<()> {
    if name.trim().is_empty() || name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
        return Err(Error::Invalid("nom Minecraft invalide".into()));
    }
    Ok(())
}

// ---------- messages ----------

#[derive(Debug, Clone, PartialEq, Eq)]
enum Body {
    Request {
        name: String,
        commit: [u8; 32],
        token: friend_code::Token,
    },
    /// REQUEST sans jeton (ancienne version de l'application).
    LegacyRequest {
        name: String,
        commit: [u8; 32],
    },
    Commit {
        commit_a: [u8; 32],
        commit_b: [u8; 32],
    },
    Reveal {
        session: [u8; 32],
        nonce: [u8; 32],
    },
    Decision {
        session: [u8; 32],
        accept: bool,
        name: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Msg {
    from: [u8; 32],
    to: [u8; 32],
    ts: u64,
    body: Body,
}

fn signed_bytes(body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(SIGN_DOMAIN.len() + body.len());
    v.extend_from_slice(SIGN_DOMAIN);
    v.extend_from_slice(body);
    v
}

fn put_str(b: &mut Vec<u8>, s: &str) {
    b.extend_from_slice(&(s.len() as u16).to_be_bytes());
    b.extend_from_slice(s.as_bytes());
}

fn encode(msg: &Msg, id: &Identity) -> Vec<u8> {
    let mut b = Vec::with_capacity(256);
    b.push(match msg.body {
        Body::Request { .. } => K_REQUEST_V2,
        Body::LegacyRequest { .. } => K_REQUEST,
        Body::Commit { .. } => K_COMMIT,
        Body::Reveal { .. } => K_REVEAL,
        Body::Decision { .. } => K_DECISION,
    });
    b.extend_from_slice(&msg.from);
    b.extend_from_slice(&msg.to);
    b.extend_from_slice(&msg.ts.to_be_bytes());
    match &msg.body {
        Body::Request { name, commit, token } => {
            put_str(&mut b, name);
            b.extend_from_slice(commit);
            b.extend_from_slice(token);
        }
        Body::LegacyRequest { name, commit } => {
            put_str(&mut b, name);
            b.extend_from_slice(commit);
        }
        Body::Commit { commit_a, commit_b } => {
            b.extend_from_slice(commit_a);
            b.extend_from_slice(commit_b);
        }
        Body::Reveal { session, nonce } => {
            b.extend_from_slice(session);
            b.extend_from_slice(nonce);
        }
        Body::Decision { session, accept, name } => {
            b.extend_from_slice(session);
            b.push(u8::from(*accept));
            put_str(&mut b, name);
        }
    }
    let sig = id.sign(&signed_bytes(&b));
    b.extend_from_slice(&sig.to_bytes());
    b
}

struct Rd<'a>(&'a [u8]);

impl Rd<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8]> {
        if self.0.len() < n {
            return Err(Error::Invalid("message tronqué".into()));
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn arr(&mut self) -> Result<[u8; 32]> {
        Ok(self.take(32)?.try_into().expect("32 octets"))
    }
    fn string(&mut self) -> Result<String> {
        let n = usize::from(u16::from_be_bytes(self.take(2)?.try_into().expect("2 octets")));
        let s = String::from_utf8(self.take(n)?.to_vec()).map_err(|_| Error::Invalid("UTF-8 invalide".into()))?;
        check_name(&s)?;
        Ok(s)
    }
}

/// Analyse puis vérifie la signature ; aucun message non signé correctement n'est exposé.
fn decode(frame: &[u8]) -> Result<Msg> {
    if frame.len() < HEADER_LEN + SIG_LEN || frame.len() > MAX_FRAME {
        return Err(Error::Invalid("taille de message invalide".into()));
    }
    let (body, sig) = frame.split_at(frame.len() - SIG_LEN);
    let mut r = Rd(body);
    let kind = r.take(1)?[0];
    let from = r.arr()?;
    let to = r.arr()?;
    let ts = u64::from_be_bytes(r.take(8)?.try_into().expect("8 octets"));
    let parsed = match kind {
        K_REQUEST => Body::LegacyRequest { name: r.string()?, commit: r.arr()? },
        K_REQUEST_V2 => Body::Request {
            name: r.string()?,
            commit: r.arr()?,
            token: r.take(friend_code::TOKEN_LEN)?.try_into().expect("16 octets"),
        },
        K_COMMIT => Body::Commit { commit_a: r.arr()?, commit_b: r.arr()? },
        K_REVEAL => Body::Reveal { session: r.arr()?, nonce: r.arr()? },
        K_DECISION => {
            let session = r.arr()?;
            let accept = match r.take(1)?[0] {
                0 => false,
                1 => true,
                _ => return Err(Error::Invalid("décision invalide".into())),
            };
            Body::Decision { session, accept, name: r.string()? }
        }
        _ => return Err(Error::Invalid("type de message inconnu".into())),
    };
    if !r.0.is_empty() {
        return Err(Error::Invalid("octets en trop".into()));
    }
    let sig = Signature::from_bytes(sig.try_into().expect("64 octets"));
    if !Identity::verify(&hex::encode(from), &signed_bytes(body), &sig) {
        return Err(Error::Auth("signature invalide".into()));
    }
    Ok(Msg { from, to, ts, body: parsed })
}

fn commitment(pk: &[u8; 32], nonce: &[u8; 32]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(COMMIT_DOMAIN);
    h.update(pk);
    h.update(nonce);
    h.finalize().into()
}

fn session_id(commit_a: &[u8; 32], commit_b: &[u8; 32]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(SESSION_DOMAIN);
    h.update(commit_a);
    h.update(commit_b);
    h.finalize().into()
}

fn random32() -> [u8; 32] {
    let mut n = [0u8; 32];
    rand::rand_core::UnwrapErr(rand::rngs::SysRng).fill_bytes(&mut n);
    n
}

/// Destinataire, expéditeur attendu et horodatage borné (anti-rejeu).
fn check_header(m: &Msg, expected_from: Option<&[u8; 32]>, me: &[u8; 32]) -> Result<()> {
    if &m.to != me {
        return Err(Error::Auth("message destiné à un autre pair".into()));
    }
    if expected_from.is_some_and(|f| f != &m.from) {
        return Err(Error::Auth("expéditeur inattendu".into()));
    }
    if m.ts.abs_diff(now_secs()) > MAX_SKEW_SECS {
        return Err(Error::Auth("horodatage hors fenêtre".into()));
    }
    Ok(())
}

/// L'hôte a-t-il fermé avec ce code applicatif ([`TOKEN_REFUSED`], [`CROSSED`]) ? L'erreur du flux peut arriver avant
/// l'enregistrement de la raison de fermeture : on attend brièvement.
async fn closed_with(conn: &Connection, code: u32) -> bool {
    let is_refusal = |c: &Connection| matches!(c.close_reason(), Some(ConnectionError::ApplicationClosed(a)) if u64::from(a.error_code) == u64::from(code));
    if is_refusal(conn) {
        return true;
    }
    let _ = tokio::time::timeout(Duration::from_millis(500), conn.closed()).await;
    is_refusal(conn)
}

// ---------- framing ----------

async fn write_frame(send: &mut SendStream, data: &[u8]) -> Result<()> {
    if data.len() > MAX_FRAME {
        return Err(Error::Invalid("message trop grand".into()));
    }
    send.write_all(&(data.len() as u32).to_be_bytes()).await.map_err(net)?;
    send.write_all(data).await.map_err(net)
}

async fn read_frame(recv: &mut RecvStream, timeout: Duration) -> Result<Vec<u8>> {
    let fut = async {
        let mut len = [0u8; 4];
        recv.read_exact(&mut len).await.map_err(net)?;
        let len = u32::from_be_bytes(len) as usize;
        if len == 0 || len > MAX_FRAME {
            return Err(Error::Invalid("taille de message hors bornes".into()));
        }
        let mut buf = vec![0u8; len];
        recv.read_exact(&mut buf).await.map_err(net)?;
        Ok(buf)
    };
    tokio::time::timeout(timeout, fut).await.map_err(|_| Error::Network("délai dépassé".into()))?
}

// ---------- état partagé ----------

struct Decision {
    accept: bool,
    reply: oneshot::Sender<Result<()>>,
}

#[derive(Default)]
struct State {
    active: HashSet<String>,
    pending: HashMap<String, oneshot::Sender<Decision>>,
    attempts: HashMap<String, VecDeque<Instant>>,
    seen: HashMap<[u8; 32], Instant>,
    outgoing: HashMap<String, Outgoing>,
    /// Compteur des demandes sortantes : distingue une demande de sa remplaçante au même pair.
    next_out: u64,
}

/// Demande sortante en cours : sa génération, et de quoi l'annuler quand elle attend la décision.
#[derive(Default)]
struct Outgoing {
    id: u64,
    cancel: Option<oneshot::Sender<()>>,
    /// La connexion vers l'ami a abouti (voir [`crate::friend_crossing`]).
    connected: bool,
    /// L'ami nous a envoyé sa demande au même moment et c'est la sienne qui est gardée.
    superseded: bool,
}

struct Shared {
    identity: Arc<Identity>,
    db: Arc<FriendsDb>,
    sink: EventSink,
    cfg: FriendConfig,
    me: [u8; 32],
    name: Mutex<String>,
    state: Mutex<State>,
    handshakes: Arc<Semaphore>,
    /// Jeton courant du code ami : seules les nouvelles demandes qui le portent sont admises.
    token: Mutex<friend_code::Token>,
    /// Reçoit l'adresse (relais + IP) du demandeur dont la demande vient d'être acceptée.
    addr_sink: Mutex<Option<AddrSink>>,
}

/// Réservation d'un « état par pair » ; libérée à la fin (RAII).
struct Admission {
    shared: Arc<Shared>,
    peer: String,
}

impl Drop for Admission {
    fn drop(&mut self) {
        let mut st = lock(&self.shared.state);
        st.active.remove(&self.peer);
        st.pending.remove(&self.peer);
    }
}

struct OutGuard {
    shared: Arc<Shared>,
    peer: String,
    id: u64,
}

impl Drop for OutGuard {
    fn drop(&mut self) {
        // Ne retire que sa propre demande : après une annulation, le pair peut déjà avoir une remplaçante.
        let mut st = lock(&self.shared.state);
        if st.outgoing.get(&self.peer).is_some_and(|o| o.id == self.id) {
            st.outgoing.remove(&self.peer);
        }
    }
}

impl Shared {
    fn my_name(&self) -> String {
        lock(&self.name).clone()
    }

    fn sign(&self, to: [u8; 32], body: Body) -> Vec<u8> {
        encode(&Msg { from: self.me, to, ts: now_secs(), body }, &self.identity)
    }

    /// Contrôles anti-spam, puis réservation. Appelé uniquement après vérification de signature.
    fn admit(self: &Arc<Self>, peer: &str, commit: &[u8; 32]) -> Result<Admission> {
        let stored = self.db.request_count()?;
        let mut st = lock(&self.state);
        let now = Instant::now();
        st.seen.retain(|_, t| now.duration_since(*t) < Duration::from_secs(2 * MAX_SKEW_SECS));
        if st.seen.contains_key(commit) {
            return Err(Error::Auth("rejeu".into()));
        }
        if st.seen.len() >= MAX_SEEN
            || stored >= self.cfg.max_stored_requests
            || st.active.len() >= self.cfg.max_pending_total
            || st.active.contains(peer)
        {
            return Err(Error::Other("limite atteinte".into()));
        }
        let window = self.cfg.rate_window;
        st.attempts.retain(|_, q| {
            q.retain(|t| now.duration_since(*t) < window);
            !q.is_empty()
        });
        let q = st.attempts.entry(peer.to_string()).or_default();
        if q.len() >= self.cfg.max_requests_per_peer {
            return Err(Error::Other("limite par pair atteinte".into()));
        }
        q.push_back(now);
        st.seen.insert(*commit, now);
        st.active.insert(peer.to_string());
        Ok(Admission { shared: self.clone(), peer: peer.to_string() })
    }

    /// Côté B : une connexion entrante complète.
    ///
    /// `permit` est le créneau de poignée de main : il est rendu dès que notre REVEAL est écrit, avant
    /// l'attente de la décision (600 s), pour que la demande en attente ne bloque pas les suivantes.
    async fn respond(
        self: &Arc<Self>,
        conn: &Connection,
        send: &mut SendStream,
        recv: &mut RecvStream,
        permit: OwnedSemaphorePermit,
    ) -> Result<()> {
        let t = self.cfg.io_timeout;
        let m1 = decode(&read_frame(recv, t).await?)?;
        let (name, commit_a, token) = match &m1.body {
            Body::Request { name, commit, token } => (name, commit, Some(token)),
            Body::LegacyRequest { name, commit } => (name, commit, None),
            _ => return Err(Error::Invalid("REQUEST attendu".into())),
        };
        check_header(&m1, Some(conn.remote_id().as_bytes()), &self.me)?;
        if m1.from == self.me {
            return Err(Error::Invalid("demande à soi-même".into()));
        }
        let peer = hex::encode(m1.from);
        if self.db.is_friend(&peer)? {
            return Err(Error::Invalid("déjà ami".into()));
        }
        // Nouvelle demande : le jeton doit être le courant, vérifié avant `admit` (un refus ne consomme ni
        // quota ni entrée « vu »). Absent ou périmé : fermeture applicative lisible par le demandeur.
        if !token.is_some_and(|t| friend_code::token_eq(t, &lock(&self.token))) {
            conn.close(TOKEN_REFUSED.into(), TOKEN_REFUSED_REASON);
            return Err(Error::Auth("jeton du code ami absent ou périmé".into()));
        }
        // Demande croisée (voir `friend_crossing`) : refus immédiat si la nôtre est gardée ; sinon la nôtre ne cède
        // qu'une fois celle-ci admise et sa poignée de main faite (plus bas), jamais pour une demande qui échoue.
        if self.crossing_for(&peer, &m1.from) == Crossing::KeepMine {
            conn.close(CROSSED.into(), CROSSED_REASON);
            return Err(Error::Other("demandes croisées : la nôtre est gardée".into()));
        }
        let adm = self.admit(&peer, commit_a)?;

        let nonce_b = random32();
        let commit_b = commitment(&self.me, &nonce_b);
        let session = session_id(commit_a, &commit_b);
        let reply = self.sign(m1.from, Body::Commit { commit_a: *commit_a, commit_b });
        write_frame(send, &reply).await?;

        let m2 = decode(&read_frame(recv, t).await?)?;
        check_header(&m2, Some(&m1.from), &self.me)?;
        let Body::Reveal { session: s2, nonce: nonce_a } = m2.body else {
            return Err(Error::Invalid("REVEAL attendu".into()));
        };
        if s2 != session {
            return Err(Error::Auth("session inconnue".into()));
        }
        if commitment(&m1.from, &nonce_a) != *commit_a {
            return Err(Error::Integrity {
                expected: hex::encode(commit_a),
                actual: hex::encode(commitment(&m1.from, &nonce_a)),
            });
        }
        write_frame(send, &self.sign(m1.from, Body::Reveal { session, nonce: nonce_b })).await?;
        // Poignée de main terminée : la suite (SQLite, attente de décision) ne coûte plus de CPU de handshake.
        drop(permit);
        if !self.yield_to_incoming(&peer, &m1.from) {
            conn.close(CROSSED.into(), CROSSED_REASON);
            return Err(Error::Other("demandes croisées : la nôtre est gardée".into()));
        }

        let code = verify_code(&self.me, &m1.from, &nonce_b, &nonce_a);
        let req = FriendRequest {
            public_key: peer.clone(),
            name: name.clone(),
            verify_code: code,
            received_at: now_secs() as i64,
        };
        self.db.upsert_request(&req, Direction::In)?;
        let (tx, rx) = oneshot::channel();
        lock(&self.state).pending.insert(peer.clone(), tx);
        // Pair authentifié (signatures, engagement, admission) : on retient l'adresse de sa connexion,
        // utilisée seulement si la demande est acceptée.
        let observed = observed_addr(conn);
        (self.sink)(FriendEvent::IncomingRequest(req));

        let outcome = tokio::select! {
            d = rx => d.ok(),
            _ = recv.read_to_end(16) => None,
            () = tokio::time::sleep(self.cfg.decision_ttl) => None,
        };
        let Some(d) = outcome else {
            self.drop_undecided(&peer);
            drop(adm);
            return Ok(());
        };
        let msg = self.sign(m1.from, Body::Decision { session, accept: d.accept, name: self.my_name() });
        if d.accept {
            let sink = lock(&self.addr_sink).clone();
            if let Some(s) = sink {
                s(observed);
            }
        }
        let written = write_frame(send, &msg).await;
        let _ = send.finish();
        // Décision écrite : le pair n'est plus « actif », il peut redemander tout de suite (sinon son renvoi après un refus
        // échouerait pendant l'attente de fermeture ci-dessous).
        drop(adm);
        if written.is_ok() {
            // Attend que A ait lu et fermé la connexion avant de libérer la connexion.
            let _ = tokio::time::timeout(Duration::from_secs(5), conn.closed()).await;
        } else {
            self.drop_undecided(&peer);
        }
        let _ = d.reply.send(written.map_err(|e| Error::Network(e.to_string())));
        conn.close(0u32.into(), b"done");
        Ok(())
    }

    /// Décision de croisement pour une demande reçue de `peer`, sans rien changer ([`crate::friend_crossing`]).
    fn crossing_for(&self, peer: &str, from: &[u8; 32]) -> Crossing {
        let st = lock(&self.state);
        crossing(st.outgoing.get(peer).map(|o| o.connected), &self.me, from)
    }

    /// Demande reçue admise et poignée de main faite : notre demande vers ce pair, s'il y en a une, cède. Réévaluée ici
    /// (notre connexion a pu aboutir entre-temps). Faux : la nôtre est gardée, celle-ci doit être refusée.
    fn yield_to_incoming(&self, peer: &str, from: &[u8; 32]) -> bool {
        let mut st = lock(&self.state);
        let Some(o) = st.outgoing.get_mut(peer) else {
            return true;
        };
        match crossing(Some(o.connected), &self.me, from) {
            Crossing::KeepMine => false,
            Crossing::None | Crossing::StopDialing | Crossing::YieldMine => {
                o.superseded = true;
                if let Some(tx) = o.cancel.take() {
                    let _ = tx.send(());
                }
                true
            }
        }
    }

    /// Retire une demande qui ne peut plus être décidée (flux fermé, délai écoulé, écriture échouée) et
    /// prévient l'interface si la ligne existait encore.
    fn drop_undecided(&self, peer: &str) {
        lock(&self.state).pending.remove(peer);
        if self.db.remove_request(peer).unwrap_or(false) {
            (self.sink)(FriendEvent::RequestRemoved(peer.to_string()));
        }
    }

    async fn decide(&self, public_key: &str, accept: bool) -> Result<()> {
        let tx = lock(&self.state)
            .pending
            .remove(public_key)
            .ok_or_else(|| Error::NotFound(format!("demande {public_key}")))?;
        let (reply, rx) = oneshot::channel();
        tx.send(Decision { accept, reply }).map_err(|_| Error::NotFound(format!("demande {public_key} expirée")))?;
        tokio::time::timeout(self.cfg.io_timeout * 2, rx)
            .await
            .map_err(|_| Error::Network("délai dépassé".into()))?
            .map_err(|_| Error::Network("connexion perdue".into()))?
    }
}

// ---------- handler (côté B) ----------

/// Gestionnaire du protocole, à enregistrer sur un `Router` (déjà fait par `FriendService::start`).
#[derive(Clone)]
pub struct FriendHandler {
    shared: Arc<Shared>,
}

impl fmt::Debug for FriendHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FriendHandler")
    }
}

impl ProtocolHandler for FriendHandler {
    async fn accept(&self, conn: Connection) -> std::result::Result<(), AcceptError> {
        let Ok(permit): std::result::Result<OwnedSemaphorePermit, _> =
            self.shared.handshakes.clone().try_acquire_owned()
        else {
            conn.close(0u32.into(), b"");
            return Ok(());
        };
        let io = self.shared.cfg.io_timeout;
        let Ok(Ok((mut send, mut recv))) = tokio::time::timeout(io, conn.accept_bi()).await else {
            return Ok(());
        };
        if let Err(e) = self.shared.respond(&conn, &mut send, &mut recv, permit).await {
            // Rejet silencieux : aucune réponse, simple fermeture.
            tracing::debug!("demande d'ami rejetée : {e}");
            conn.close(0u32.into(), b"");
        }
        Ok(())
    }
}

// ---------- service ----------

/// Service d'ajout d'ami : accepte les demandes en tâche de fond et en envoie.
pub struct FriendService {
    shared: Arc<Shared>,
    endpoint: Endpoint,
    router: Option<Router>,
}

impl FriendService {
    /// Démarre avec les limites par défaut. Crée un `Router` propre à l'endpoint ; si l'application
    /// a déjà un `Router`, utiliser [`FriendService::attach`] et enregistrer [`FriendService::handler`].
    pub fn start(
        endpoint: Endpoint,
        identity: Arc<Identity>,
        db: Arc<FriendsDb>,
        event_sink: EventSink,
    ) -> Result<Self> {
        Self::start_with_config(endpoint, identity, db, event_sink, FriendConfig::default())
    }

    pub fn start_with_config(
        endpoint: Endpoint,
        identity: Arc<Identity>,
        db: Arc<FriendsDb>,
        event_sink: EventSink,
        cfg: FriendConfig,
    ) -> Result<Self> {
        let mut svc = Self::attach(endpoint, identity, db, event_sink, cfg)?;
        let router = Router::builder(svc.endpoint.clone()).accept(ALPN, svc.handler()).spawn();
        svc.router = Some(router);
        Ok(svc)
    }

    /// Sans `Router` : l'appelant enregistre `handler()` sous `ALPN`.
    pub fn attach(
        endpoint: Endpoint,
        identity: Arc<Identity>,
        db: Arc<FriendsDb>,
        event_sink: EventSink,
        cfg: FriendConfig,
    ) -> Result<Self> {
        // L'attente d'une décision est un état de session (flux de l'ami). Après un arrêt, les demandes
        // reçues en base ne sont plus décidables : on les retire plutôt que d'afficher des cartes mortes.
        match db.remove_incoming_requests() {
            Ok(n) if n > 0 => tracing::debug!("{n} demande(s) d'ami orpheline(s) retirée(s) au démarrage"),
            Ok(_) => {}
            Err(e) => tracing::warn!("purge des demandes d'ami orphelines impossible : {e}"),
        }
        let me = identity.public_key().to_bytes();
        let name = format!("Joueur-{}", &hex::encode(me)[..8]);
        let shared = Arc::new(Shared {
            identity,
            db,
            sink: event_sink,
            handshakes: Arc::new(Semaphore::new(cfg.max_concurrent_handshakes.max(1))),
            cfg,
            me,
            name: Mutex::new(name),
            state: Mutex::new(State::default()),
            // Jeton aléatoire par défaut : sans `set_code_token`, aucun code déjà diffusé n'est accepté.
            token: Mutex::new(friend_code::new_token()),
            addr_sink: Mutex::new(None),
        });
        Ok(Self { shared, endpoint, router: None })
    }

    /// Destinataire de l'adresse d'un demandeur accepté (à persister) : appelé avant la réponse
    /// d'acceptation, donc avant le retour de [`FriendService::accept`].
    pub fn set_addr_sink(&self, sink: AddrSink) {
        *lock(&self.shared.addr_sink) = Some(sink);
    }

    pub fn handler(&self) -> FriendHandler {
        FriendHandler { shared: self.shared.clone() }
    }

    /// Jeton courant du code ami (à appeler au démarrage et à chaque régénération du code). Les demandes
    /// déjà admises restent valides ; les nouvelles demandes portant un autre jeton sont refusées.
    pub fn set_code_token(&self, token: friend_code::Token) {
        *lock(&self.shared.token) = token;
    }

    /// Jeton courant.
    pub fn code_token(&self) -> friend_code::Token {
        *lock(&self.shared.token)
    }

    /// Nom Minecraft déclaré dans les demandes et acceptations.
    pub fn set_name(&self, name: &str) -> Result<()> {
        check_name(name)?;
        *lock(&self.shared.name) = name.to_string();
        Ok(())
    }

    pub async fn shutdown(&self) {
        if let Some(r) = &self.router {
            let _ = r.shutdown().await;
        }
    }

    /// Envoie une demande au pair du code ami. Renvoie le code de vérification à comparer à l'oral ;
    /// la décision de l'autre côté est attendue en tâche de fond (`Accepted` / `Refused`).
    pub async fn send_request(&self, code: &str) -> Result<VerifyCode> {
        let sh = &self.shared;
        let payload = friend_code::parse(code)?;
        let peer_bytes = payload.public_key;
        if peer_bytes == sh.me {
            return Err(Error::Invalid("on ne peut pas s'ajouter soi-même".into()));
        }
        let peer = hex::encode(peer_bytes);
        if sh.db.is_friend(&peer)? {
            return Err(Error::Invalid("déjà ami".into()));
        }
        let out_id = {
            let mut st = lock(&sh.state);
            if st.outgoing.contains_key(&peer) {
                return Err(Error::Invalid("une demande est déjà en cours pour ce pair".into()));
            }
            st.next_out += 1;
            let id = st.next_out;
            st.outgoing.insert(peer.clone(), Outgoing { id, ..Outgoing::default() });
            id
        };
        let guard = OutGuard { shared: sh.clone(), peer: peer.clone(), id: out_id };

        let id = EndpointId::from_bytes(&peer_bytes).map_err(|_| Error::Invalid("clé publique invalide".into()))?;
        // Le code ne porte que la clé : les adresses viennent de la découverte de l'endpoint (DHT) ou de la mémoire.
        let addr = EndpointAddr::new(id);

        let t = sh.cfg.io_timeout;
        let conn = self.dial(addr, &peer, out_id).await?;
        let (mut send, mut recv) = tokio::time::timeout(t, conn.open_bi())
            .await
            .map_err(|_| Error::Network("délai dépassé".into()))?
            .map_err(net)?;

        let nonce_a = random32();
        let commit_a = commitment(&sh.me, &nonce_a);
        let first = async {
            write_frame(
                &mut send,
                &sh.sign(peer_bytes, Body::Request { name: sh.my_name(), commit: commit_a, token: payload.token }),
            )
            .await?;
            read_frame(&mut recv, t).await
        }
        .await;
        let frame = match first {
            Ok(f) => f,
            // L'hôte a fermé avec le code « jeton périmé » : message clair plutôt qu'une erreur réseau.
            Err(e) => return Err(self.handshake_error(&conn, &peer, out_id, e).await),
        };
        let m = decode(&frame)?;
        check_header(&m, Some(&peer_bytes), &sh.me)?;
        let Body::Commit { commit_a: echoed, commit_b } = m.body else {
            return Err(Error::Invalid("COMMIT attendu".into()));
        };
        if echoed != commit_a {
            return Err(Error::Auth("engagement non reconnu".into()));
        }
        let session = session_id(&commit_a, &commit_b);
        // Les deux engagements sont échangés : on peut révéler.
        write_frame(&mut send, &sh.sign(peer_bytes, Body::Reveal { session, nonce: nonce_a })).await?;

        let m = decode(&read_frame(&mut recv, t).await?)?;
        check_header(&m, Some(&peer_bytes), &sh.me)?;
        let Body::Reveal { session: s2, nonce: nonce_b } = m.body else {
            return Err(Error::Invalid("REVEAL attendu".into()));
        };
        if s2 != session {
            return Err(Error::Auth("session inconnue".into()));
        }
        let actual = commitment(&peer_bytes, &nonce_b);
        if actual != commit_b {
            return Err(Error::Integrity { expected: hex::encode(commit_b), actual: hex::encode(actual) });
        }
        let code = verify_code(&sh.me, &peer_bytes, &nonce_a, &nonce_b);

        // L'attente de la décision peut être annulée (`cancel_request`). Si la demande a déjà été remplacée ou
        // annulée entre-temps, on s'arrête là.
        let (cancel_tx, mut cancel_rx) = oneshot::channel::<()>();
        {
            let mut st = lock(&sh.state);
            match st.outgoing.get_mut(&peer) {
                Some(o) if o.id == out_id && o.superseded => {
                    conn.close(CANCELLED.into(), b"annulee");
                    return Err(Error::Other(CROSSED_MSG.into()));
                }
                Some(o) if o.id == out_id => o.cancel = Some(cancel_tx),
                _ => return Err(Error::Other("Demande annulée.".into())),
            }
        }
        let shared = sh.clone();
        tokio::spawn(async move {
            let _guard = guard;
            let wait = shared.cfg.decision_ttl + shared.cfg.io_timeout;
            let mut cancelled = false;
            let result: Result<()> = async {
                let frame = tokio::select! {
                    r = read_frame(&mut recv, wait) => r?,
                    _ = &mut cancel_rx => {
                        cancelled = true;
                        return Ok(());
                    }
                };
                let m = decode(&frame)?;
                check_header(&m, Some(&peer_bytes), &shared.me)?;
                let Body::Decision { session: s3, accept, name } = m.body else {
                    return Err(Error::Invalid("DECISION attendue".into()));
                };
                if s3 != session {
                    return Err(Error::Auth("session inconnue".into()));
                }
                if accept {
                    let friend = Friend {
                        public_key: hex::encode(peer_bytes),
                        name,
                        trust: TrustLevel::Ask,
                        added_at: now_secs() as i64,
                    };
                    shared.db.add_friend(&friend)?;
                    (shared.sink)(FriendEvent::Accepted(friend));
                } else {
                    (shared.sink)(FriendEvent::Refused(hex::encode(peer_bytes)));
                }
                Ok(())
            }
            .await;
            if let Err(e) = result {
                tracing::debug!("décision d'ami non appliquée : {e}");
                (shared.sink)(FriendEvent::Expired(hex::encode(peer_bytes)));
            }
            if cancelled {
                // Flux et connexion fermés sans décision : chez l'ami, la demande disparaît (`RequestRemoved`).
                conn.close(CANCELLED.into(), b"annulee");
                // Cédée à la demande croisée de l'ami (rare : les deux connexions avaient abouti) : l'interface, qui
                // attendait une réponse, est prévenue ; la demande de l'ami s'affiche à côté.
                if lock(&shared.state)
                    .outgoing
                    .get(&hex::encode(peer_bytes))
                    .is_some_and(|o| o.id == out_id && o.superseded)
                {
                    (shared.sink)(FriendEvent::Expired(hex::encode(peer_bytes)));
                }
            } else {
                let _ = send.finish();
                conn.close(0u32.into(), b"ok");
            }
        });
        Ok(code)
    }

    /// Compose l'ami jusqu'à le joindre, pendant `dial_window` : son adresse peut tarder à venir de la DHT, et un pare-feu
    /// fermé s'ouvre dès que l'ami nous compose à son tour (demandes croisées). S'arrête si la demande est annulée ou
    /// si celle de l'ami, arrivée entre-temps, est gardée.
    async fn dial(&self, addr: EndpointAddr, peer: &str, out_id: u64) -> Result<Connection> {
        let sh = &self.shared;
        let deadline = Instant::now() + sh.cfg.dial_window;
        let mut pause = DIAL_PAUSE;
        loop {
            self.still_dialing(peer, out_id)?;
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Error::Other(UNREACHABLE_MSG.into()));
            }
            let attempt = tokio::time::timeout(sh.cfg.io_timeout.min(left), self.endpoint.connect(addr.clone(), ALPN));
            tokio::pin!(attempt);
            // Une annulation (ou la demande croisée de l'ami) arrête la tentative en cours sans attendre son délai.
            let outcome = loop {
                tokio::select! {
                    r = &mut attempt => break r,
                    () = tokio::time::sleep(DIAL_CHECK) => self.still_dialing(peer, out_id)?,
                }
            };
            match outcome {
                Ok(Ok(conn)) => {
                    let mut st = lock(&sh.state);
                    return match st.outgoing.get_mut(peer) {
                        Some(o) if o.id == out_id && !o.superseded => {
                            o.connected = true;
                            Ok(conn)
                        }
                        Some(o) if o.id == out_id => Err(Error::Other(CROSSED_MSG.into())),
                        _ => Err(Error::Other("Demande annulée.".into())),
                    };
                }
                Ok(Err(e)) => tracing::debug!("ami pas encore joignable : {e}"),
                Err(_) => tracing::debug!("ami pas encore joignable : délai de connexion"),
            }
            self.pause(pause.min(deadline.saturating_duration_since(Instant::now())), peer, out_id).await?;
            pause = (pause * 2).min(DIAL_PAUSE_MAX);
        }
    }

    /// Attend `d` entre deux tentatives, en s'arrêtant dès que la demande n'est plus à composer.
    async fn pause(&self, d: Duration, peer: &str, out_id: u64) -> Result<()> {
        let until = Instant::now() + d;
        while Instant::now() < until {
            tokio::time::sleep(DIAL_CHECK.min(until.saturating_duration_since(Instant::now()))).await;
            self.still_dialing(peer, out_id)?;
        }
        Ok(())
    }

    /// Erreur si la demande n'est plus à composer : annulée, remplacée, ou cédée à la demande croisée de l'ami.
    fn still_dialing(&self, peer: &str, out_id: u64) -> Result<()> {
        match lock(&self.shared.state).outgoing.get(peer) {
            Some(o) if o.id == out_id && o.superseded => Err(Error::Other(CROSSED_MSG.into())),
            Some(o) if o.id == out_id => Ok(()),
            _ => Err(Error::Other("Demande annulée.".into())),
        }
    }

    /// Message d'un échec de poignée de main : jeton refusé, demande croisée gardée chez l'ami, ou erreur brute.
    async fn handshake_error(&self, conn: &Connection, peer: &str, out_id: u64, e: Error) -> Error {
        if closed_with(conn, TOKEN_REFUSED).await {
            return Error::Other(STALE_CODE_MSG.into());
        }
        let superseded = lock(&self.shared.state).outgoing.get(peer).is_some_and(|o| o.id == out_id && o.superseded);
        if superseded || closed_with(conn, CROSSED).await {
            return Error::Other(CROSSED_MSG.into());
        }
        e
    }

    /// Annule la demande envoyée à ce pair (clé publique hex). Le pair est libéré tout de suite (une nouvelle
    /// demande est possible) et la demande disparaît chez lui. `false` : rien en cours (pas une erreur).
    /// Aucun événement n'est émis. Si l'ami décide au même instant, il peut avoir accepté sans que nous le
    /// sachions : il suffit alors de le redemander.
    pub fn cancel_request(&self, public_key: &str) -> bool {
        match lock(&self.shared.state).outgoing.remove(public_key) {
            Some(o) => {
                if let Some(tx) = o.cancel {
                    let _ = tx.send(());
                }
                true
            }
            None => false,
        }
    }

    /// Accepte une demande reçue : envoie l'acceptation signée puis crée l'ami.
    /// Si la demande n'est plus décidable (flux fermé, délai écoulé, redémarrage), la ligne est retirée
    /// et l'erreur demande de la renvoyer.
    pub async fn accept(&self, public_key: &str) -> Result<Friend> {
        match self.shared.decide(public_key, true).await {
            Ok(()) => {}
            Err(Error::NotFound(_)) => {
                self.shared.db.remove_request(public_key)?;
                return Err(Error::Other("Cette demande a expiré : demande à ton ami de la renvoyer.".into()));
            }
            Err(e) => return Err(e),
        }
        self.shared.db.accept_request(public_key)
    }

    /// Refuse une demande reçue : envoie le refus signé puis retire la demande. Une demande qui n'est
    /// plus décidable (expirée, orpheline) est simplement retirée : le refus réussit.
    pub async fn refuse(&self, public_key: &str) -> Result<()> {
        match self.shared.decide(public_key, false).await {
            Ok(()) | Err(Error::NotFound(_)) => {}
            Err(e) => return Err(e),
        }
        self.shared.db.remove_request(public_key)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
