//! Backend P2P en cours de démarrage.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use core_lib::types::{Friend, ManifestFile, Presence, VerifyCode};
use core_lib::unknown_mods::UnknownReport;
use p2p_lib::friend_code::FriendCodePayload;
use p2p_lib::invite::InviteMessage;
use p2p_lib::join_request::JoinAnswer;
use p2p_lib::transfer::plan::Plan;

use super::lock;
use crate::p2p_backend::{BoxFuture, HostManifest, P2pBackend, ProgressFn, TransferControl};

/// Délai maximal d'attente du backend P2P par une commande avant de renvoyer « en démarrage ».
const BACKEND_WAIT: std::time::Duration = std::time::Duration::from_secs(30);
const STARTING_MSG: &str = "le réseau entre amis est en cours de démarrage, réessayez dans un instant";

type Ready = Option<Result<Arc<dyn P2pBackend>, String>>;

/// Backend P2P en cours de démarrage : l'UI s'affiche tout de suite ; les opérations réseau asynchrones
/// attendent (bornées) que le vrai backend soit prêt, les lectures synchrones répondent « hors ligne ».
pub struct PendingBackend {
    tx: tokio::sync::watch::Sender<Ready>,
    rx: tokio::sync::watch::Receiver<Ready>,
    name: Mutex<Option<String>>,
}

impl Default for PendingBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl PendingBackend {
    pub fn new() -> Self {
        let (tx, rx) = tokio::sync::watch::channel(None);
        Self { tx, rx, name: Mutex::new(None) }
    }

    /// Le backend réel est prêt : débloque les commandes en attente et rejoue le pseudo déclaré entre-temps.
    pub fn ready(&self, be: Arc<dyn P2pBackend>) {
        if let Some(n) = lock(&self.name).take() {
            be.set_display_name(&n);
        }
        self.tx.send_replace(Some(Ok(be)));
    }

    /// Le démarrage a échoué : les commandes en attente reçoivent ce message.
    pub fn failed(&self, msg: String) {
        self.tx.send_replace(Some(Err(msg)));
    }

    fn current(&self) -> Option<Arc<dyn P2pBackend>> {
        match &*self.rx.borrow() {
            Some(Ok(b)) => Some(b.clone()),
            _ => None,
        }
    }

    async fn wait(&self) -> Result<Arc<dyn P2pBackend>, String> {
        let mut rx = self.rx.clone();
        let fut = rx.wait_for(|v| v.is_some());
        let got = tokio::time::timeout(BACKEND_WAIT, fut).await.map_err(|_| STARTING_MSG.to_string())?;
        let v = got.map_err(|_| STARTING_MSG.to_string())?;
        match v.as_ref() {
            Some(Ok(b)) => Ok(b.clone()),
            Some(Err(e)) => Err(e.clone()),
            None => Err(STARTING_MSG.to_string()),
        }
    }
}

impl P2pBackend for PendingBackend {
    fn presence(&self, public_key: &str) -> Presence {
        self.current().map(|b| b.presence(public_key)).unwrap_or(Presence::Offline)
    }
    fn set_display_name(&self, name: &str) {
        match self.current() {
            Some(b) => b.set_display_name(name),
            None => *lock(&self.name) = Some(name.to_string()),
        }
    }
    fn set_code_token(&self, token: p2p_lib::friend_code::Token) {
        if let Some(b) = self.current() {
            b.set_code_token(token);
        }
    }
    fn recontact_friend(&self, public_key: String) {
        if let Some(b) = self.current() {
            b.recontact_friend(public_key);
        }
    }
    fn send_request(&self, target: FriendCodePayload, my_name: String) -> BoxFuture<'_, Result<VerifyCode, String>> {
        Box::pin(async move { self.wait().await?.send_request(target, my_name).await })
    }
    fn accept_request(&self, public_key: String) -> BoxFuture<'_, Result<Option<Friend>, String>> {
        Box::pin(async move { self.wait().await?.accept_request(public_key).await })
    }
    fn refuse_request(&self, public_key: String) -> BoxFuture<'_, Result<bool, String>> {
        Box::pin(async move { self.wait().await?.refuse_request(public_key).await })
    }
    fn fetch_manifest(&self, friend_public_key: String) -> BoxFuture<'_, Result<HostManifest, String>> {
        Box::pin(async move { self.wait().await?.fetch_manifest(friend_public_key).await })
    }
    fn fetch_group_manifest(&self, member: String, group: [u8; 16]) -> BoxFuture<'_, Result<HostManifest, String>> {
        Box::pin(async move { self.wait().await?.fetch_group_manifest(member, group).await })
    }
    fn find_unknown_mods(&self, files: Vec<ManifestFile>, game_dir: PathBuf) -> BoxFuture<'_, Vec<String>> {
        Box::pin(async move {
            match self.wait().await {
                Ok(b) => b.find_unknown_mods(files, game_dir).await,
                Err(_) => vec![],
            }
        })
    }
    fn find_unknown_from_manifest(&self, files: Vec<ManifestFile>) -> BoxFuture<'_, UnknownReport> {
        Box::pin(async move {
            match self.wait().await {
                Ok(b) => b.find_unknown_from_manifest(files).await,
                Err(_) => UnknownReport::default(),
            }
        })
    }
    fn send_invite(&self, public_key: String, msg: InviteMessage) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move { self.wait().await?.send_invite(public_key, msg).await })
    }
    fn send_join_request(&self, public_key: String) -> BoxFuture<'_, Result<JoinAnswer, String>> {
        Box::pin(async move { self.wait().await?.send_join_request(public_key).await })
    }
    fn answer_join_request(&self, public_key: &str, accept: bool) -> bool {
        self.current().is_some_and(|b| b.answer_join_request(public_key, accept))
    }
    fn host_start_sharing(&self, instance_id: String, world_port: u16) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move { self.wait().await?.host_start_sharing(instance_id, world_port).await })
    }
    fn host_stop_sharing(&self) {
        if let Some(b) = self.current() {
            b.host_stop_sharing();
        }
    }
    fn host_set_world_port(&self, port: u16) {
        if let Some(b) = self.current() {
            b.host_set_world_port(port);
        }
    }
    fn host_cancel_join_requests(&self) {
        if let Some(b) = self.current() {
            b.host_cancel_join_requests();
        }
    }
    fn join_open_tunnel(&self, friend_public_key: String) -> BoxFuture<'_, Result<u16, String>> {
        Box::pin(async move { self.wait().await?.join_open_tunnel(friend_public_key).await })
    }
    fn hearth_open_tunnel(&self, holder: String) -> BoxFuture<'_, Result<u16, String>> {
        Box::pin(async move { self.wait().await?.hearth_open_tunnel(holder).await })
    }
    fn join_close_tunnel(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            if let Some(b) = self.current() {
                b.join_close_tunnel().await;
            }
        })
    }
    fn receive_files(
        &self,
        friend_public_key: String,
        transfer_id: String,
        plan: Plan,
        progress: ProgressFn,
        control: Arc<TransferControl>,
    ) -> BoxFuture<'_, Result<(), core_lib::types::Error>> {
        Box::pin(async move {
            let b = self.wait().await.map_err(core_lib::types::Error::Other)?;
            b.receive_files(friend_public_key, transfer_id, plan, progress, control).await
        })
    }
}
