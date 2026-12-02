//! Bail `Starting` : renouvellement, exclusion et attente du service.

use super::*;

impl HearthRuntime {
    /// Un tour de renouvellement du bail `Starting`. Faux : arrêter la boucle (exclu après une veille).
    pub(super) async fn renew_starting(self: &Arc<Self>, gid: GroupId, e: &Arc<StartingHost>) -> bool {
        let clock = self.clock();
        let verdict = lock(&e.fence).check(&*clock);
        if let FenceVerdict::Excluded(reason) = verdict {
            self.log_fence(&gid, reason);
            let base = lock(&e.lease).base_version;
            if self.fence_stops(gid, base).await {
                e.fenced.store(true, Ordering::SeqCst);
                tracing::warn!("groupe {gid} : un autre bail ou une version plus récente existe, la préparation du serveur est abandonnée");
                return false;
            }
            // Rien ne contredit : on reprend la préparation avec une nouvelle partie (`lease_id`).
            let next = {
                let mut l = lock(&e.lease);
                let fresh = Lease { seq: 1, ..l.clone() }.with_lease_id(new_lease_id());
                *l = self.resign(fresh);
                l.clone()
            };
            lock(&e.fence).mark(&*clock);
            self.broadcast_lease(gid, next).await;
            return true;
        }
        lock(&e.fence).mark(&*clock);
        let next = {
            let mut l = lock(&e.lease);
            *l = self.resign(l.renewed());
            l.clone()
        };
        self.broadcast_lease(gid, next).await;
        true
    }

    pub(super) fn log_fence(&self, gid: &GroupId, reason: FenceReason) {
        match reason {
            FenceReason::ClockSkew { skew_secs } => {
                tracing::warn!("groupe {gid} : écart de {skew_secs} s entre les horloges depuis le dernier renouvellement (veille ?) : bail non renouvelé");
            }
            FenceReason::Stale { elapsed_secs } => {
                tracing::warn!(
                    "groupe {gid} : {elapsed_secs} s depuis le dernier renouvellement du bail : bail non renouvelé"
                );
            }
        }
    }

    /// Ronde `Hello` d'un hôte qui ne doit pas renouveler : vrai si un autre bail valide ou une version plus récente que
    /// la pointe de ma partie existe (il faut s'arrêter), faux si rien ne la contredit.
    pub(super) async fn fence_stops(self: &Arc<Self>, gid: GroupId, tip_version: Option<VersionId>) -> bool {
        let round = self.probe_round(gid).await;
        let others = lock(&self.leases).active(&gid, Instant::now());
        let tip = self.point_of(&gid, tip_version);
        fence_action(&others, &round, tip) == FenceAction::StopAndFork
    }

    /// Un tour de renouvellement du bail du serveur prêt, avec auto-exclusion après veille : avant chaque renouvellement,
    /// l'écart entre l'horloge murale et l'horloge monotone depuis le dernier renouvellement (et le temps écoulé) est
    /// comparé à 60 s et au `ttl`. Au-delà, le bail n'est **pas** renouvelé : une ronde `Hello` décide. Un autre bail ou une
    /// version plus récente : `save-all flush`, `stop`, la session est publiée comme branche sans bail (`Suspend`).
    /// Sinon l'hôte reprend avec un nouveau `lease_id`.
    pub async fn renew_tick(self: &Arc<Self>, host: &Arc<ActiveHost>) -> RenewTick {
        let gid = host.group;
        let clock = self.clock();
        let verdict = lock(&host.fence).check(&*clock);
        let FenceVerdict::Excluded(reason) = verdict else {
            lock(&host.fence).mark(&*clock);
            let next = {
                let mut l = lock(&host.lease);
                *l = self.resign(l.renewed());
                l.clone()
            };
            self.broadcast_lease(gid, next).await;
            return RenewTick::Renewed;
        };
        self.log_fence(&gid, reason);
        let tip = lock(&host.tip).map(|t| t.0);
        if self.fence_stops(gid, tip).await {
            tracing::warn!("groupe {gid} : un autre bail ou une version plus récente existe, ce serveur s'arrête et publie sa session comme branche");
            host.fenced.store(true, Ordering::SeqCst);
            // `save-all flush`, puis `save-on` : l'arrêt qui suit enregistre le monde (`save-off` l'en empêcherait).
            if host.server.flush_begin().await.is_ok() {
                let _ = host.server.flush_end().await;
            }
            // Tâche détachée : la fin de partie abandonne les tâches de l'hôte, dont celle-ci.
            let (rt, g) = (self.clone(), gid);
            spawn(async move { rt.host_ended(g).await });
            return RenewTick::Fenced;
        }
        let next = {
            let mut l = lock(&host.lease);
            let fresh = Lease { seq: 1, phase: LeasePhase::Ready, ..l.clone() }.with_lease_id(new_lease_id());
            *l = self.resign(fresh);
            l.clone()
        };
        lock(&host.fence).mark(&*clock);
        self.broadcast_lease(gid, next).await;
        RenewTick::Resumed
    }

    /// La préparation du serveur est abandonnée (échec, ou un autre membre garde la main) : le bail `Starting` est relâché.
    pub async fn end_starting(self: &Arc<Self>, gid: GroupId) {
        let Some(entry) = self.take_starting_entry(&gid) else { return };
        let l = lock(&entry.lease).clone();
        lock(&self.leases).unlock_claim(&gid, &l.lease_id);
        let visit: Visit = Arc::new(move |c| {
            Box::pin(async move { c.release_lease(&gid, l.lease_id, l.seq, ReleaseReason::Handover, None).await })
        });
        self.broadcast(gid, true, visit).await;
        self.emit_state();
    }

    /// Retire le bail `Starting` (sans le relâcher) et arrête son renouvellement : le serveur prend le relais.
    pub(super) fn take_starting_entry(&self, gid: &GroupId) -> Option<Arc<StartingHost>> {
        let entry = lock(&self.starting).remove(gid)?;
        if let Some(t) = lock(&entry.task).take() {
            t.abort();
        }
        Some(entry)
    }

    /// Second temps : le serveur répond. Annonce le bail en phase `Ready` aux membres en ligne et attend une contre-annonce.
    /// `Some(holder)` : un autre membre garde la main (un serveur prêt avant le nôtre, ou, à phase égale, une version de
    /// départ plus avancée, puis la plus petite clé) : il faut le rejoindre.
    pub async fn announce_lease(self: &Arc<Self>, host: &Arc<ActiveHost>) -> Option<PeerKey> {
        let lease = lock(&host.lease).clone();
        let gid = host.group;
        self.broadcast_lease(gid, lease).await;
        tokio::time::sleep(p2p_lib::hearth::lease::CONFLICT_WAIT).await;
        self.arbitrate_now(&gid)
    }

    /// Attend que le serveur du titulaire soit prêt (son bail passe de `Starting` à `Ready`). Erreur si son bail disparaît
    /// (serveur qui n'a pas démarré, titulaire parti) ou si l'attente dépasse le délai de démarrage.
    pub async fn wait_ready(&self, gid: &GroupId, holder: &PeerKey) -> Result<(), String> {
        let deadline = Instant::now() + START_WAIT_MAX;
        loop {
            let phase = lock(&self.leases).lease_of(gid, holder, Instant::now()).map(|l| l.phase);
            match phase {
                Some(LeasePhase::Ready) => return Ok(()),
                Some(LeasePhase::Starting) if Instant::now() < deadline => {}
                _ => {
                    return Err(format!(
                        "La partie de {} ne s'est pas lancée : réessaie dans un instant.",
                        self.name_of(holder)
                    ))
                }
            }
            tokio::time::sleep(START_WAIT_POLL).await;
        }
    }

    /// Preuve de service : la connexion au tunnel de `holder` a échoué. Au deuxième échec en trois minutes, son bail est
    /// ignoré quinze minutes (« Héberger quand même » devient possible).
    pub fn service_failed(&self, gid: &GroupId, holder: &PeerKey) {
        if lock(&self.leases).report_unreachable(gid, holder, Instant::now()) {
            tracing::warn!("le serveur annoncé par {} ne répond pas : son bail est ignoré", self.name_of(holder));
        }
        self.emit_state();
    }

    /// La connexion au tunnel de `holder` a réussi.
    pub fn service_ok(&self, gid: &GroupId, holder: &PeerKey) {
        lock(&self.leases).report_reachable(gid, holder);
    }
}
