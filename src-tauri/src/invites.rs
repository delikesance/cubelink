//! Invitations « rejoins mon monde » entre amis : file en mémoire (reçues) et commandes `friend_invite*`.
//!
//! Réception : le handler iroh (`p2p_lib::invite`) identifie l'émetteur par sa connexion, refuse les non-amis
//! et borne le message ; ici on retient l'invitation (une seule par ami : la nouvelle remplace l'ancienne),
//! on émet `friend://invite` (Invite) puis `friend://invites` (Vec<Invite>, à chaque changement de la file).
//! Une invitation disparaît à son échéance (`INVITE_TTL` au plus), quand l'ami annule (il arrête de partager,
//! message `revoke`), ou quand l'utilisateur l'ignore. Aucune persistance.
//!
//! Règle de jonction (docs/hearth.md § 2) : inviter un ami (`friend_invite`) lui ouvre l'accès (`SessionAccess`) à la
//! partie en cours, comme l'acceptation de sa demande à rejoindre. Demande reçue (hôte) : événement
//! `friend://join_request` (JoinRequest) puis `friend://join_requests` (Vec<JoinRequest>, à chaque changement) ;
//! décision par `friend_join_request_answer`. Demande envoyée (invité) : `friend_join_request` attend la décision.
//!
//! Notification système : `hotkey.rs` écoute `friend://invite` (payload `Invite`, émis une fois par invitation reçue),
//! `friend://request` (demande d'ami) et `friend://join_request` (payload `JoinRequest`, une fois par demande reçue),
//! une notification par pair et par minute au plus ; un clic rouvre la fenêtre (le panneau « en jeu » avec la Scène) ; les files complètes sont dans
//! `friend_invites` / `friend://invites` et `friend_join_requests` / `friend://join_requests`. À l'écran, les demandes
//! sont affichées par le bandeau de la coque et par le panneau « en jeu ».

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use core_lib::types::Invite;
use p2p_lib::invite::InviteMessage;
use p2p_lib::join_request::{JoinAnswer, ANSWER_WINDOW};
use serde::Serialize;
use tauri::State;

use base64::Engine;

use crate::error::user_msg;
use crate::guest_pass::PassOrigin;
use crate::state::{lock, now_secs, AppState};

/// Durée de vie d'une invitation (reçue ou émise).
pub const INVITE_TTL: Duration = Duration::from_secs(5 * 60);
/// Intervalle minimal entre deux invitations envoyées au même ami.
pub const SEND_MIN_INTERVAL: Duration = Duration::from_secs(10);
/// Nombre maximal d'invitations en attente (les plus anciennes sont abandonnées).
const MAX_QUEUE: usize = 50;

static SEQ: AtomicU64 = AtomicU64::new(1);

/// Demande à rejoindre reçue d'un ami, en attente de la décision de l'hôte (événement `friend://join_request`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub struct JoinRequest {
    pub public_key: String,
    pub name: String,
    pub received_at: i64,
    /// Fin de la fenêtre de réponse : au-delà, le demandeur est prévenu que sa demande a expiré.
    pub expires_at: i64,
}

pub(crate) fn key_bytes(hex_key: &str) -> Option<[u8; 32]> {
    if hex_key.len() != 64 {
        return None;
    }
    hex::decode(hex_key).ok()?.try_into().ok()
}

impl AppState {
    fn emit_invites(&self) {
        let list = lock(&self.invites).clone();
        self.emit_event("friend://invites", &list);
    }

    /// Invitation reçue de l'ami `key` (hex). Ignorée si `key` n'est pas un ami ou si elle est déjà échue.
    /// Une annulation (`revoke`) retire les invitations de cet ami.
    pub fn invite_received(self: &Arc<Self>, key: &str, msg: InviteMessage) {
        if msg.revoke {
            self.invite_remove(|i| i.public_key == key);
            return;
        }
        let Some(friend) = self.friends.get_friend(key).ok().flatten() else { return };
        let now = now_secs();
        let expires_at = msg.expires_at.min(now + INVITE_TTL.as_secs() as i64);
        if msg.validate().is_err() || expires_at <= now {
            return;
        }
        let world_icon = msg.icon.as_deref().and_then(icon_data_url);
        let inv = Invite {
            id: format!("inv-{now}-{}", SEQ.fetch_add(1, Ordering::Relaxed)),
            public_key: key.to_string(),
            name: friend.name,
            world_name: msg.world_name,
            minecraft: msg.minecraft,
            received_at: now,
            expires_at,
            pack: msg.pack,
            world_icon,
        };
        {
            let mut q = lock(&self.invites);
            q.retain(|i| i.public_key != key);
            q.push(inv.clone());
            let extra = q.len().saturating_sub(MAX_QUEUE);
            q.drain(..extra);
        }
        self.emit_event("friend://invite", &inv);
        self.emit_invites();
        // Expiration : un réveil à l'échéance (la lecture de la file purge aussi, voir `friend_invites`).
        let me = Arc::downgrade(self);
        let wait = Duration::from_secs((expires_at - now).max(0) as u64) + Duration::from_millis(100);
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(wait).await;
            if let Some(st) = me.upgrade() {
                st.invites_purge_expired(now_secs());
            }
        });
    }

    fn emit_join_requests(&self) {
        let list = lock(&self.join_requests).clone();
        self.emit_event("friend://join_requests", &list);
    }

    /// Demande à rejoindre reçue de l'ami `key` (hex) : la retient (une seule par ami) et prévient l'interface.
    pub fn join_request_received(&self, key: &str) {
        let Some(friend) = self.friends.get_friend(key).ok().flatten() else { return };
        let now = now_secs();
        let req = JoinRequest {
            public_key: key.to_string(),
            name: friend.name,
            received_at: now,
            expires_at: now + ANSWER_WINDOW.as_secs() as i64,
        };
        {
            let mut q = lock(&self.join_requests);
            q.retain(|r| r.public_key != key);
            q.push(req.clone());
            let extra = q.len().saturating_sub(MAX_QUEUE);
            q.drain(..extra);
        }
        self.emit_event("friend://join_request", &req);
        self.emit_join_requests();
    }

    /// La demande de l'ami `key` n'attend plus rien (décidée, expirée, retirée ou annulée).
    pub fn join_request_ended(&self, key: &str) {
        let changed = {
            let mut q = lock(&self.join_requests);
            let before = q.len();
            q.retain(|r| r.public_key != key);
            q.len() != before
        };
        if changed {
            self.emit_join_requests();
        }
    }

    /// Le partage s'arrête : les demandes reçues ne valent plus rien.
    pub(crate) fn join_requests_clear(&self) {
        let had = {
            let mut q = lock(&self.join_requests);
            let had = !q.is_empty();
            q.clear();
            had
        };
        if had {
            self.emit_join_requests();
        }
    }

    /// Demandes à rejoindre en attente d'une décision.
    pub fn friend_join_requests(&self) -> Vec<JoinRequest> {
        lock(&self.join_requests).clone()
    }

    /// Hôte : accepte ou refuse la demande de l'ami `public_key`. Accepter ouvre l'accès à la partie en cours.
    pub fn friend_join_request_answer(&self, public_key: &str, accept: bool) -> Result<(), String> {
        self.check_friend(public_key)?;
        let decided = self.backend().answer_join_request(public_key, accept);
        self.join_request_ended(public_key);
        if decided {
            Ok(())
        } else {
            Err("cette demande n'est plus valable (expirée, retirée, ou rien n'est partagé)".into())
        }
    }

    /// Invité : demande à l'ami `public_key` de rejoindre sa partie ; attend sa décision.
    pub async fn friend_join_request(&self, public_key: &str) -> Result<JoinAnswer, String> {
        self.check_friend(public_key)?;
        if !lock(&self.join_requests_out).insert(public_key.to_string()) {
            return Err("une demande est déjà en attente chez cet ami".into());
        }
        self.emit_join_asks();
        let res =
            self.backend().send_join_request(public_key.to_string()).await.map_err(|e| crate::error::sanitize(&e));
        lock(&self.join_requests_out).remove(public_key);
        self.emit_join_asks();
        res
    }

    fn invite_remove(&self, pred: impl Fn(&Invite) -> bool) -> bool {
        let changed = {
            let mut q = lock(&self.invites);
            let before = q.len();
            q.retain(|i| !pred(i));
            q.len() != before
        };
        if changed {
            self.emit_invites();
        }
        changed
    }

    /// Un ami vient d'être retiré : oublie ses invitations reçues, ses demandes à rejoindre (reçues ou en cours
    /// d'envoi) et l'invitation qu'on lui a envoyée.
    pub(crate) fn invites_forget_friend(&self, key: &str) {
        self.invite_remove(|i| i.public_key == key);
        // Le demandeur en attente reçoit un refus plutôt que de patienter jusqu'à l'expiration.
        self.backend().answer_join_request(key, false);
        self.join_request_ended(key);
        if lock(&self.join_requests_out).remove(key) {
            self.emit_join_asks();
        }
        lock(&self.invites_sent).remove(key);
    }

    /// Retire les invitations échues à `now` (secondes) ; émet `friend://invites` si la file a changé.
    pub fn invites_purge_expired(&self, now: i64) {
        self.invite_remove(|i| i.expires_at <= now);
    }

    /// Invitations en attente (les échues sont purgées d'abord).
    pub fn friend_invites(&self) -> Vec<Invite> {
        self.invites_purge_expired(now_secs());
        lock(&self.invites).clone()
    }

    /// Ignore (ou consomme) une invitation ; sans effet si elle n'existe plus.
    pub fn friend_invite_dismiss(&self, id: &str) {
        self.invite_remove(|i| i.id == id);
    }

    /// Envoie à l'ami `public_key` une invitation à rejoindre notre monde ouvert (bouton « Inviter »). Refusé tant
    /// qu'une invitation précédente attend encore que l'ami entre.
    pub async fn friend_invite(&self, public_key: &str) -> Result<(), String> {
        self.invite_friend(public_key, PassOrigin::Invite).await
    }

    /// Invitation avec son origine : `Invite` (bouton) ou `AllFriends` (réglage « tous mes amis », renouvelée tant que
    /// le monde est ouvert ; sans effet envers un ami dont l'hôte a retiré l'accès pendant cette partie).
    pub(crate) async fn invite_friend(&self, public_key: &str, origin: PassOrigin) -> Result<(), String> {
        let host = self
            .host_state()
            .filter(|h| h.world_port.is_some())
            .ok_or("ouvrez d'abord votre monde au réseau local pour inviter un ami")?;
        self.check_friend(public_key)?;
        if self.access.serving_group() {
            return Err("ce serveur est celui d'un groupe : ajoute cet ami au groupe pour qu'il y joue".into());
        }
        let key = key_bytes(public_key).ok_or("cet ami est inconnu")?;
        if origin == PassOrigin::AllFriends && self.access.was_removed(&key) {
            return Ok(());
        }
        if origin == PassOrigin::Invite && self.access.has_pending_invite(&key) {
            return Err("invitation déjà envoyée : elle attend que ton ami la rejoigne".into());
        }
        let inst = self.instances.get(&host.instance_id).map_err(|e| user_msg(&e))?;
        {
            let mut sent = lock(&self.invites_sent);
            sent.retain(|_, t| t.elapsed() < INVITE_TTL);
            if sent.get(public_key).is_some_and(|t| t.elapsed() < SEND_MIN_INTERVAL) {
                return Err("invitation déjà envoyée à cet ami, patientez quelques secondes".into());
            }
            sent.insert(public_key.to_string(), Instant::now());
        }
        // Monde réellement ouvert (dernier `session.lock`) et son icône ; à défaut, le nom de l'instance.
        let world = self.instances.game_dir(&host.instance_id).ok().and_then(|d| core_lib::world::current_world(&d));
        let (world_name, icon) = match world {
            Some(w) => (clip(&w.name), w.icon_png.map(|b| B64.encode(b))),
            None => (clip(&inst.name), None),
        };
        let msg = InviteMessage {
            world_name,
            minecraft: inst.minecraft,
            expires_at: now_secs() + INVITE_TTL.as_secs() as i64,
            revoke: false,
            pack: Some(clip(&inst.name)),
            icon,
        };
        // L'accès précède l'invitation : l'ami qui la reçoit peut rejoindre aussitôt.
        let newly = self.access.allow_friend(&key, origin);
        let res = self.backend().send_invite(public_key.to_string(), msg).await.map_err(|e| crate::error::sanitize(&e));
        if res.is_err() {
            lock(&self.invites_sent).remove(public_key);
            if newly {
                // Seulement l'accès solo pas encore utilisé : jamais un groupe Hearth ni un invité déjà entré.
                self.access.revoke_unused_pass(&key);
            }
        }
        res
    }

    /// Le partage s'arrête : prévient (au mieux) les amis invités récemment que l'invitation n'est plus valable.
    pub(crate) fn invites_revoke_sent(&self) {
        let keys: Vec<String> = {
            let mut sent = lock(&self.invites_sent);
            sent.retain(|_, t| t.elapsed() < INVITE_TTL);
            sent.drain().map(|(k, _)| k).collect()
        };
        if keys.is_empty() {
            return;
        }
        let backend = self.backend();
        tauri::async_runtime::spawn(async move {
            for k in keys {
                let _ = backend.send_invite(k, InviteMessage::revocation()).await;
            }
        });
    }
}

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// Texte d'invitation : sans caractère de contrôle, au plus 64 caractères.
fn clip(s: &str) -> String {
    let t: String = s.chars().filter(|c| !c.is_control()).take(64).collect();
    if t.trim().is_empty() {
        "Monde".into()
    } else {
        t
    }
}

/// Icône reçue (base64) → data URL, seulement si c'est un PNG d'au plus 64 px de côté.
fn icon_data_url(b64: &str) -> Option<String> {
    let bytes = B64.decode(b64).ok()?;
    core_lib::world::is_valid_icon(&bytes).then(|| format!("data:image/png;base64,{}", B64.encode(&bytes)))
}

/// Invite un ami dans mon monde ouvert (refusé si aucun monde n'est ouvert).
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn friend_invite(state: State<'_, Arc<AppState>>, public_key: String) -> Result<(), String> {
    state.friend_invite(&public_key).await
}

/// Demandes à rejoindre mon monde reçues d'amis, en attente de réponse.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn friend_join_requests(state: State<'_, Arc<AppState>>) -> Result<Vec<JoinRequest>, String> {
    Ok(state.friend_join_requests())
}

/// Accepte ou refuse la demande à rejoindre d'un ami.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn friend_join_request_answer(
    state: State<'_, Arc<AppState>>,
    public_key: String,
    accept: bool,
) -> Result<(), String> {
    state.friend_join_request_answer(&public_key, accept)
}

/// Demande à un ami de rejoindre son monde ; renvoie `accepted`, `refused` ou `expired`.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn friend_join_request(state: State<'_, Arc<AppState>>, public_key: String) -> Result<JoinAnswer, String> {
    state.friend_join_request(&public_key).await
}

/// Invitations reçues en attente.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn friend_invites(state: State<'_, Arc<AppState>>) -> Result<Vec<Invite>, String> {
    Ok(state.friend_invites())
}

/// Écarte une invitation reçue.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn friend_invite_dismiss(state: State<'_, Arc<AppState>>, id: String) -> Result<(), String> {
    state.friend_invite_dismiss(&id);
    Ok(())
}

#[cfg(test)]
mod tests;
