//! Commandes amis : code ami, liste, demandes. Le transport passe par `P2pBackend` (provisoire).

use std::sync::Arc;

use core_lib::types::{Error, Friend, FriendCode, FriendRequest, Presence, VerifyCode};
use p2p_lib::friend_code::{self, FriendCodePayload};
use serde::Serialize;
use tauri::State;

use crate::error::user_msg;
use crate::state::{lock, now_secs, AppState};

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct FriendWithPresence {
    pub friend: Friend,
    pub presence: Presence,
    /// Un jeu tourne chez cet ami : seul cas où on peut lui demander à rejoindre (faux hors ligne et pour une ancienne version).
    pub in_game: bool,
    /// Dernière fois vu en ligne (secondes Unix), si connu.
    pub last_seen: Option<i64>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct RequestsPage {
    pub items: Vec<FriendRequest>,
    pub total: usize,
}

const MAX_PAGE: usize = 500;

/// Refus d'une demande à quelqu'un qui est déjà ami ; l'écran d'ajout y reconnaît le cas « mettre à jour ses adresses ».
pub const ALREADY_FRIEND_MSG: &str = "cette personne est déjà dans vos amis";

fn valid_key(k: &str) -> Result<(), String> {
    if k.len() == 64 && k.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        Ok(())
    } else {
        Err("clé publique invalide".into())
    }
}

/// Écrit le jeton (hex) de façon atomique : fichier temporaire puis renommage.
fn write_token(path: &std::path::Path, token: &friend_code::Token) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, hex::encode(token))?;
    std::fs::rename(&tmp, path)
}

impl AppState {
    /// Jeton courant du code ami. En mémoire d'abord ; sinon lu dans le fichier ; sinon (premier lancement, ou
    /// migration depuis l'ancien `friend_code_epoch`) tiré au hasard : les anciens codes sont alors périmés, ce
    /// qui est voulu.
    pub fn code_token(&self) -> friend_code::Token {
        let mut cur = lock(&self.code_token);
        if let Some(t) = *cur {
            return t;
        }
        let stored = std::fs::read_to_string(&self.paths.code_token_file)
            .ok()
            .and_then(|s| hex::decode(s.trim()).ok())
            .and_then(|b| friend_code::Token::try_from(b).ok())
            // Ancien jeton long (codes `mcl1-` d'avant la DHT) : il ne tient pas dans un code court, il est remplacé.
            .filter(friend_code::is_short_token);
        let token = stored.unwrap_or_else(|| {
            let t = friend_code::new_token();
            // Écriture ratée : le jeton reste valable pour cette session (le code affiché et le jeton
            // accepté restent identiques) ; au prochain lancement, un nouveau sera tiré.
            let _ = write_token(&self.paths.code_token_file, &t);
            let _ = std::fs::remove_file(&self.paths.legacy_epoch_file);
            t
        });
        *cur = Some(token);
        token
    }

    fn code_payload(&self, token: friend_code::Token) -> FriendCodePayload {
        FriendCodePayload { public_key: self.identity.public_key().to_bytes(), token }
    }

    fn encode_code(&self, token: friend_code::Token) -> FriendCode {
        FriendCode(friend_code::encode(&self.code_payload(token)))
    }

    /// Mon lien ami `cubelink://add/<code>` : même charge utile et même jeton que `friend_my_code`.
    pub fn friend_my_link(&self) -> String {
        friend_code::encode_link(&self.code_payload(self.code_token()))
    }

    /// Reprend (une seule fois) le lien ami reçu du système et pas encore lu par l'interface.
    pub fn friend_take_pending_link(&self) -> Option<String> {
        lock(&self.pending_link).take()
    }

    pub fn profile_name(&self) -> Option<String> {
        match lock(&self.profile).clone() {
            Some(core_lib::types::Profile::Online { name, .. })
            | Some(core_lib::types::Profile::Offline { name, .. }) => Some(name),
            None => None,
        }
    }

    pub fn friend_my_code(&self) -> FriendCode {
        self.encode_code(self.code_token())
    }

    pub fn friend_regenerate_code(&self) -> Result<FriendCode, String> {
        let next = friend_code::new_token();
        // Le verrou est pris avant l'écriture : un `code_token()` concurrent (premier lancement) ne peut pas
        // écraser le fichier avec un autre jeton que celui de la mémoire.
        let mut cur = lock(&self.code_token);
        // Écrit d'abord : si le disque refuse, ni le code affiché ni le jeton accepté ne changent.
        write_token(&self.paths.code_token_file, &next)
            .map_err(|_| "impossible d'enregistrer le nouveau code".to_string())?;
        let _ = std::fs::remove_file(&self.paths.legacy_epoch_file);
        *cur = Some(next);
        drop(cur);
        // Effet immédiat sur le réseau : l'ancien code ne permet plus de NOUVELLE demande. Les amis déjà
        // acceptés et les demandes déjà admises ne sont pas touchés.
        self.backend().set_code_token(next);
        Ok(self.encode_code(next))
    }

    pub fn friend_list(&self) -> Result<Vec<FriendWithPresence>, String> {
        let list = self.friends.list_friends().map_err(|e| user_msg(&e))?;
        Ok(list
            .into_iter()
            .map(|f| {
                let presence = self.backend().presence(&f.public_key);
                if presence == Presence::Online {
                    self.last_seen.touch(&f.public_key, now_secs());
                }
                let last_seen = self.last_seen.get(&f.public_key);
                let in_game = presence == Presence::Online && self.backend().in_game(&f.public_key);
                FriendWithPresence { friend: f, presence, in_game, last_seen }
            })
            .collect())
    }

    /// Validation locale du code (sans réseau) : format, pas soi-même, pas déjà ami.
    pub fn check_friend_code(&self, code: &str) -> Result<FriendCodePayload, String> {
        let (payload, key) = self.parse_other_code(code)?;
        if self.friends.is_friend(&key).map_err(|e| user_msg(&e))? {
            return Err(ALREADY_FRIEND_MSG.into());
        }
        Ok(payload)
    }

    /// Décode un code ami qui n'est pas le nôtre : (charge utile, clé hex).
    pub(crate) fn parse_other_code(&self, code: &str) -> Result<(FriendCodePayload, String), String> {
        let payload = friend_code::parse(code).map_err(|e| match e {
            // Code d'une autre version : le dire plutôt que « invalide » (le code est correct, le format a changé).
            Error::Invalid(m) if m == friend_code::LEGACY_CODE_MSG || m == friend_code::NEWER_CODE_MSG => m,
            _ => "code ami invalide : vérifiez qu'il commence par mcl2-".to_string(),
        })?;
        let key = payload.public_key.iter().map(|b| format!("{b:02x}")).collect::<String>();
        if key == self.identity.public_key_hex() {
            return Err("c'est votre propre code ami".into());
        }
        Ok((payload, key))
    }

    pub async fn friend_send_request(&self, code: &str) -> Result<VerifyCode, String> {
        let payload = self.check_friend_code(code)?;
        let Some(my_name) = self.profile_name() else {
            return Err("connectez-vous avant d'ajouter un ami".into());
        };
        self.backend().set_display_name(&my_name);
        self.backend().send_request(payload, my_name).await
    }

    pub fn friend_requests(&self, offset: usize, limit: usize, query: Option<String>) -> Result<RequestsPage, String> {
        let limit = limit.min(MAX_PAGE);
        let q = query.as_deref().map(str::trim).filter(|q| !q.is_empty());
        let items = self.friends.list_requests(offset, limit, q).map_err(|e| user_msg(&e))?;
        let total = match q {
            None => self.friends.request_count().map_err(|e| user_msg(&e))?,
            Some(_) => self.friends.list_requests(0, 1_000_000, q).map_err(|e| user_msg(&e))?.len(),
        };
        Ok(RequestsPage { items, total })
    }

    pub async fn friend_accept(&self, public_key: &str) -> Result<(), String> {
        valid_key(public_key)?;
        if let Some(name) = self.profile_name() {
            self.backend().set_display_name(&name);
        }
        if self
            .backend()
            .accept_request(public_key.to_string())
            .await
            .map_err(|e| crate::error::sanitize(&e))?
            .is_some()
        {
            return Ok(());
        }
        self.friends.accept_request(public_key).map_err(|e| user_msg(&e))?;
        Ok(())
    }

    /// Annule la demande d'ami envoyée avec ce code : le pair est libéré tout de suite et la demande disparaît chez
    /// lui. Idempotent (rien en cours, ou déjà décidée : `Ok`). Pas de vérification « déjà ami » ici : on peut annuler
    /// juste après une acceptation.
    pub fn friend_cancel_request(&self, code: &str) -> Result<(), String> {
        let payload = friend_code::parse(code)
            .map_err(|_| "code ami invalide : vérifiez qu'il commence par mcl2-".to_string())?;
        let key = hex::encode(payload.public_key);
        self.backend().cancel_request(&key);
        Ok(())
    }

    pub async fn friend_refuse(&self, public_key: &str) -> Result<(), String> {
        valid_key(public_key)?;
        if self.backend().refuse_request(public_key.to_string()).await.map_err(|e| crate::error::sanitize(&e))? {
            return Ok(());
        }
        self.friends.remove_request(public_key).map_err(|e| user_msg(&e))?;
        Ok(())
    }

    /// Règle le niveau de confiance d'un ami : `Always` = « Installer ses mods sans me demander » (jars inconnus ou non
    /// vérifiés de CET ami, voir `join_plan`). Idempotent ; ami inconnu : refusé.
    pub fn friend_set_trust(&self, public_key: &str, trust: core_lib::types::TrustLevel) -> Result<(), String> {
        valid_key(public_key)?;
        self.friends.set_trust(public_key, trust).map_err(|e| match e {
            core_lib::types::Error::NotFound(_) => "cet ami est inconnu".to_string(),
            e => user_msg(&e),
        })
    }

    /// Retire un ami : il disparaît de la base (adresses comprises), perd l'accès d'invité en cours, et tout ce qui
    /// venait de lui est oublié (invitations, demandes à rejoindre, demande d'ami en file, dernière présence).
    /// Sans l'amitié, la sonde de présence est refusée et la revérification du tunnel (500 ms) coupe sa connexion.
    /// Idempotent : un ami déjà retiré n'est pas une erreur. Les groupes Hearth ne sont pas touchés.
    pub fn friend_remove(&self, public_key: &str) -> Result<(), String> {
        valid_key(public_key)?;
        let key = public_key;
        // Base d'abord : sans l'amitié, `may_join` refuse déjà, même si la révocation arrivait après.
        self.friends.remove_friend(key).map_err(|e| user_msg(&e))?;
        if let Some(k) = hex::decode(key).ok().and_then(|b| <[u8; 32]>::try_from(b).ok()) {
            self.access.revoke_guest(&k);
        }
        self.last_seen.forget(key);
        self.invites_forget_friend(key);
        self.friends.remove_request(key).map_err(|e| user_msg(&e))?;
        Ok(())
    }

    /// Refuse toutes les demandes. Les 20 premiers demandeurs sont prévenus (refus signé via le protocole ami,
    /// 3 s max chacun, au mieux) ; les autres, et ceux injoignables, sont simplement retirés localement.
    pub async fn friend_refuse_all(&self) -> Result<usize, String> {
        const NOTIFY_MAX: usize = 20;
        let total = self.friends.request_count().map_err(|e| user_msg(&e))?;
        let pending = self.friends.list_requests(0, NOTIFY_MAX, None).map_err(|e| user_msg(&e))?;
        for r in pending {
            let backend = self.backend();
            let fut = backend.refuse_request(r.public_key.clone());
            let _ = tokio::time::timeout(std::time::Duration::from_secs(3), fut).await;
        }
        self.friends.remove_all_requests().map_err(|e| user_msg(&e))?;
        Ok(total)
    }
}

/// Test de connexion réseau (Paramètres → « Tester ma connexion »).
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn net_test(state: State<'_, Arc<AppState>>) -> Result<crate::p2p_backend::NetTest, String> {
    state.backend().net_test().await
}

/// Mon code ami court (`mcl2-…`, 64 caractères) : clé publique et **jeton aléatoire de 6 octets** (fichier `p2p/friend_code_token`, créé au premier appel ; un ancien jeton long est remplacé), sans aucune adresse : l'ami retrouve nos adresses dans la DHT Mainline. C'est le seul format de code : un ancien code `mcl1-` (qui portait des adresses) est refusé avec un message dédié. Ce n'est pas un secret d'authentification (le code se partage) : le jeton sert à couper les anciens codes.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn friend_my_code(state: State<'_, Arc<AppState>>) -> Result<FriendCode, String> {
    Ok(state.friend_my_code())
}

/// Mon lien ami `cubelink://add/<code>` (bouton « Copier mon lien »). Même charge utile que `friend_my_code`, donc même jeton : « Générer un nouveau code » invalide aussi les anciens liens. Un clic sur ce lien ne fait que préremplir « Ajouter un ami » chez celui qui le reçoit.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn friend_my_link(state: State<'_, Arc<AppState>>) -> Result<String, String> {
    Ok(state.friend_my_link())
}

/// Lien ami `cubelink://add/…` ouvert depuis le système (clic, `xdg-open`, argument de lancement) et pas encore repris : le rend puis l'oublie (`null` si rien n'attend). Appelé au démarrage de l'interface et à chaque événement `friend://link`. Le lien n'est jamais validé ni envoyé ici : l'interface le met dans « Ajouter un ami », l'envoi reste un geste de l'utilisateur.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn friend_take_pending_link(state: State<'_, Arc<AppState>>) -> Result<Option<String>, String> {
    Ok(state.friend_take_pending_link())
}

/// Génère un nouveau jeton (écrit sur disque avant tout changement, puis pris en compte tout de suite par le réseau) et renvoie le nouveau code. L'ancien code est refusé pour les **nouvelles** demandes d'ami ; les amis déjà acceptés et les demandes déjà reçues ne sont pas touchés. La clé publique ne change pas : l'appareil reste joignable par la connexion de base (présence). L'ancien fichier `friend_code_epoch` est ignoré et supprimé : les codes `mcl1-` d'avant le jeton (version 1) sont périmés.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn friend_regenerate_code(state: State<'_, Arc<AppState>>) -> Result<FriendCode, String> {
    state.friend_regenerate_code()
}

/// Amis, avec leur présence, `in_game` (un jeu tourne chez l'ami : seul cas où « Demander à rejoindre » est proposé ; faux hors ligne et pour un ami d'une ancienne version) et la dernière fois vus en ligne.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn friend_list(state: State<'_, Arc<AppState>>) -> Result<Vec<FriendWithPresence>, String> {
    state.friend_list()
}

/// Envoie une demande d'ami à partir de son code ; renvoie le code de vérification à comparer. Erreurs propres au jeton : code d'une ancienne version (sans jeton, refusé sans connexion : « Ce code ami vient d'une ancienne version de Cubelink… »), code d'une version plus récente, code révoqué par l'hôte (« Ce code ami n'est plus valide : demande à ton ami de te renvoyer son code actuel. »).
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn friend_send_request(state: State<'_, Arc<AppState>>, code: String) -> Result<VerifyCode, String> {
    state.friend_send_request(&code).await
}

/// Annule la demande d'ami envoyée avec ce code (celui passé à `friend_send_request`) : le pair est libéré tout de suite (une nouvelle demande est possible) et la demande disparaît chez lui. Idempotent : rien en cours n'est pas une erreur. Aucun événement `friend://accepted` / `friend://refused` n'est émis pour une demande annulée.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn friend_cancel_request(state: State<'_, Arc<AppState>>, code: String) -> Result<(), String> {
    state.friend_cancel_request(&code)
}

/// Demandes d'amis reçues, par page, filtrées par nom.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn friend_requests(
    state: State<'_, Arc<AppState>>,
    offset: usize,
    limit: usize,
    query: Option<String>,
) -> Result<RequestsPage, String> {
    state.friend_requests(offset, limit, query)
}

/// Accepte une demande d'ami. Si la demande n'est plus décidable (expirée, redémarrage), la ligne est retirée et l'erreur est « Cette demande a expiré : demande à ton ami de la renvoyer. »
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn friend_accept(state: State<'_, Arc<AppState>>, public_key: String) -> Result<(), String> {
    state.friend_accept(&public_key).await
}

/// Refuse une demande d'ami. Réussit aussi si la demande a expiré (la ligne est simplement retirée).
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn friend_refuse(state: State<'_, Arc<AppState>>, public_key: String) -> Result<(), String> {
    state.friend_refuse(&public_key).await
}

/// Refuse toutes les demandes ; renvoie leur nombre.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn friend_refuse_all(state: State<'_, Arc<AppState>>) -> Result<usize, String> {
    state.friend_refuse_all().await
}

/// Règle la confiance envers un ami : `always` = « Installer ses mods sans me demander » (ses jars inconnus ne demandent plus l'accord ; les scripts KubeJS et les exécutables restent bloqués ou demandés). Idempotent ; ami inconnu refusé.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn friend_set_trust(
    state: State<'_, Arc<AppState>>,
    public_key: String,
    trust: core_lib::types::TrustLevel,
) -> Result<(), String> {
    state.friend_set_trust(&public_key, trust)
}

/// Retire un ami : accès d'invité en cours révoqué (le tunnel se coupe, la sonde de présence est refusée), invitations, demandes à rejoindre et demande en file de cet ami oubliées. Réussit aussi s'il n'est déjà plus ami ; les groupes Hearth ne sont pas touchés.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn friend_remove(state: State<'_, Arc<AppState>>, public_key: String) -> Result<(), String> {
    state.friend_remove(&public_key)
}

#[cfg(test)]
mod tests;
