//! Implémentation du contrat `P2pBackend` par le backend Iroh.

use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;
use std::time::Duration;

use core_lib::types::{Error, Friend, ManifestFile, Presence, TransferProgress, VerifyCode};
use core_lib::unknown_mods::UnknownReport;
use p2p_lib::friend_code::{self, FriendCodePayload};
use p2p_lib::invite::{send_invite as p2p_send_invite, InviteMessage};
use p2p_lib::join_request::{send_join_request as p2p_send_join_request, Decision, JoinAnswer};
use p2p_lib::manifest_channel::{
    fetch_group_manifest as p2p_fetch_group_manifest, fetch_manifest as p2p_fetch_manifest,
};
use p2p_lib::transfer::plan::Plan;
use p2p_lib::transfer::recv::RecvOptions;
use p2p_lib::transfer::resume::ResumableReceive;

use super::fetcher::Fetcher;
use super::watchdog::{run_with_watchdog, Activity, WATCHDOG_GRACE};
use super::IrohBackend;
use crate::error::user_msg;
use crate::p2p_backend::{BoxFuture, Cmd, HostManifest, NetTest, P2pBackend, ProgressFn, TransferControl};
use crate::state::lock;

impl P2pBackend for IrohBackend {
    fn net_test(&self) -> BoxFuture<'_, Result<NetTest, String>> {
        Box::pin(async move { Ok(self.net_test_impl().await) })
    }
    fn presence(&self, public_key: &str) -> Presence {
        let Some(k) = hex::decode(public_key).ok().and_then(|b| <[u8; 32]>::try_from(b).ok()) else {
            return Presence::Offline;
        };
        self.presence.snapshot().get(&k).copied().unwrap_or(Presence::Offline)
    }

    fn in_game(&self, public_key: &str) -> bool {
        hex::decode(public_key)
            .ok()
            .and_then(|b| <[u8; 32]>::try_from(b).ok())
            .is_some_and(|k| self.presence.in_game(&k))
    }

    fn set_display_name(&self, name: &str) {
        let _ = self.friends_svc.set_name(name);
    }

    fn set_code_token(&self, token: friend_code::Token) {
        self.friends_svc.set_code_token(token);
    }

    fn recontact_friend(&self, public_key: String) {
        let Some(key) = hex::decode(&public_key).ok().and_then(|b| <[u8; 32]>::try_from(b).ok()) else {
            return;
        };
        // Sans attendre le prochain tour de sonde : l'endpoint cherche l'ami par sa clé (DHT) s'il ne répond pas aux
        // adresses mémorisées, et l'ami redevient « en ligne » dès qu'il répond.
        let presence = self.presence.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                presence.probe_now(key).await;
            });
        }
    }

    fn send_request(
        &self,
        target: FriendCodePayload,
        my_name: String,
    ) -> BoxFuture<'_, std::result::Result<VerifyCode, String>> {
        Box::pin(async move {
            let _ = self.friends_svc.set_name(&my_name);
            self.friends_svc.send_request(&friend_code::encode(&target)).await.map_err(|e| user_msg(&e))
        })
    }

    fn send_invite(&self, public_key: String, msg: InviteMessage) -> BoxFuture<'_, std::result::Result<(), String>> {
        Box::pin(async move {
            self.ensure_reachable(&public_key).await?;
            let addr = self.addr_for(&public_key)?;
            p2p_send_invite(&self.endpoint, addr, &msg).await
        })
    }

    fn send_join_request(&self, public_key: String) -> BoxFuture<'_, std::result::Result<JoinAnswer, String>> {
        Box::pin(async move {
            self.ensure_reachable(&public_key).await?;
            let addr = self.addr_for(&public_key)?;
            p2p_send_join_request(&self.endpoint, addr).await
        })
    }

    fn answer_join_request(&self, public_key: &str, accept: bool) -> bool {
        let Some(key) = hex::decode(public_key).ok().and_then(|b| <[u8; 32]>::try_from(b).ok()) else { return false };
        self.join_requests.answer(&key, if accept { Decision::Accept } else { Decision::Refuse })
    }

    fn accept_request(&self, public_key: String) -> BoxFuture<'_, std::result::Result<Option<Friend>, String>> {
        Box::pin(async move {
            let f = self.friends_svc.accept(&public_key).await.map_err(|e| user_msg(&e))?;
            if let Some(k) = hex::decode(&f.public_key).ok().and_then(|b| <[u8; 32]>::try_from(b).ok()) {
                let p = self.presence.clone();
                tokio::spawn(async move {
                    p.probe_now(k).await;
                });
            }
            Ok(Some(f))
        })
    }

    fn cancel_request(&self, public_key: &str) -> bool {
        self.friends_svc.cancel_request(public_key)
    }

    fn refuse_request(&self, public_key: String) -> BoxFuture<'_, std::result::Result<bool, String>> {
        Box::pin(async move {
            self.friends_svc.refuse(&public_key).await.map_err(|e| user_msg(&e))?;
            Ok(true)
        })
    }

    fn fetch_manifest(&self, key: String) -> BoxFuture<'_, std::result::Result<HostManifest, String>> {
        Box::pin(async move {
            self.ensure_reachable(&key).await?;
            let addr = self.addr_for(&key)?;
            let manifest = p2p_fetch_manifest(&self.endpoint, addr).await.map_err(|e| match e {
                Error::Other(m) => m,
                e => user_msg(&e),
            })?;
            // p2p ne transporte pas d'indication de l'hôte : voir `find_unknown_mods` (côté invité, après réception).
            Ok(HostManifest { manifest })
        })
    }

    fn fetch_group_manifest(
        &self,
        member: String,
        group: [u8; 16],
    ) -> BoxFuture<'_, std::result::Result<HostManifest, String>> {
        Box::pin(async move {
            let addr = self.addr_for(&member)?;
            let manifest = p2p_fetch_group_manifest(&self.endpoint, addr, group).await.map_err(|e| match e {
                Error::Other(m) => m,
                e => user_msg(&e),
            })?;
            Ok(HostManifest { manifest })
        })
    }

    fn find_unknown_from_manifest(&self, files: Vec<ManifestFile>) -> BoxFuture<'_, UnknownReport> {
        (self.opts.manifest_unknown_finder)(files)
    }

    fn find_unknown_mods(&self, files: Vec<ManifestFile>, game_dir: PathBuf) -> BoxFuture<'_, Vec<String>> {
        (self.opts.unknown_finder)(files, game_dir)
    }

    fn receive_files(
        &self,
        key: String,
        transfer_id: String,
        plan: Plan,
        progress: ProgressFn,
        control: Arc<TransferControl>,
    ) -> BoxFuture<'_, std::result::Result<(), Error>> {
        Box::pin(async move {
            let addr = self.addr_for(&key).map_err(Error::Invalid)?;
            let peer = self.transport.add_peer(addr);
            let activity = Arc::new(Activity::new());
            activity.touch();
            let (peers, transport, pkey) = (self.peers.clone(), self.transport.clone(), key.clone());
            let refresh: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
                let stored = lock(&peers).get(&pkey).cloned();
                if let Some(a) = stored {
                    transport.add_peer(a);
                }
            });
            let fetcher = Arc::new(Fetcher {
                inner: self.transport.clone(),
                cut_at: self.cut_at.clone(),
                calls: AtomicUsize::new(0),
                activity: activity.clone(),
                stall_retry: self.opts.stall_retry,
                refresh,
                dirty: std::sync::atomic::AtomicBool::new(false),
            });
            let mut cfg = self.opts.resume.clone();
            cfg.opts = RecvOptions { ..cfg.opts };
            let rr = Arc::new(ResumableReceive::recover(
                &transfer_id,
                plan,
                &peer,
                fetcher,
                &self.store_root,
                self.store.clone(),
                cfg,
            )?);
            let r2 = rr.clone();
            control.set_hook(Box::new(move |c| match c {
                Cmd::Pause => r2.pause(),
                Cmd::Resume => r2.resume(),
                Cmd::Cancel => r2.cancel(),
            }));
            let (a2, r3, c2) = (activity.clone(), rr.clone(), control.clone());
            let touch = {
                let a = activity.clone();
                move |p: TransferProgress| {
                    a.touch();
                    progress(p)
                }
            };
            let inactivity = self.opts.inactivity;
            let poll = (inactivity / 4).clamp(Duration::from_millis(50), Duration::from_secs(1));
            let res = run_with_watchdog(
                async { rr.run(&touch).await.map(|_| ()) },
                &a2,
                || c2.is_paused(),
                || r3.cancel(),
                inactivity,
                poll,
                WATCHDOG_GRACE,
            )
            .await;
            self.transport.close_peer(&peer);
            res
        })
    }

    fn host_start_sharing(
        &self,
        instance_id: String,
        world_port: u16,
    ) -> BoxFuture<'_, std::result::Result<(), String>> {
        Box::pin(async move { self.host_start_sharing_impl(&instance_id, world_port).await })
    }

    fn host_stop_sharing(&self) {
        self.host_stop_sharing_impl();
    }

    fn host_set_world_port(&self, port: u16) {
        self.tunnel.set_world_port(port);
    }

    fn host_cancel_join_requests(&self) {
        self.join_requests.cancel_all();
    }

    fn join_open_tunnel(&self, key: String) -> BoxFuture<'_, std::result::Result<u16, String>> {
        Box::pin(async move { self.open_tunnel_impl(key, true).await })
    }

    fn hearth_open_tunnel(&self, key: String) -> BoxFuture<'_, std::result::Result<u16, String>> {
        // Un membre du groupe n'est pas forcément notre ami : pas de sonde de présence, le tunnel dit lui-même s'il est refusé.
        Box::pin(async move { self.open_tunnel_impl(key, false).await })
    }

    fn join_close_tunnel(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move { self.close_guest_tunnel().await })
    }

    fn test_cut_guest_connection(&self) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            match self.guest_tunnel.lock().await.as_ref() {
                Some(t) => {
                    t.force_drop_connection();
                    true
                }
                None => false,
            }
        })
    }
}
