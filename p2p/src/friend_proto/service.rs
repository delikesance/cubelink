//! Service d'ajout d'ami : démarrage, réglages et décisions locales (accepter, refuser, annuler).

use std::sync::{Arc, Mutex};

use core_lib::types::{Error, Friend, Result};
use iroh::protocol::Router;
use iroh::Endpoint;
use tokio::sync::Semaphore;

use super::respond::FriendHandler;
use super::state::{Shared, State};
use super::{check_name, EventSink, FriendConfig, ALPN};
use crate::friend_code;
use crate::friends_db::FriendsDb;
use crate::identity::Identity;
use crate::presence::AddrSink;
use crate::util::lock;

/// Service d'ajout d'ami : accepte les demandes en tâche de fond et en envoie.
pub struct FriendService {
    pub(super) shared: Arc<Shared>,
    pub(super) endpoint: Endpoint,
    pub(super) router: Option<Router>,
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
