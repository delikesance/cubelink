//! Revendication du bail d'hôte et arbitrage entre candidats.

use super::*;

impl HearthRuntime {
    /// Envoie `lease` aux membres en ligne.
    pub(super) async fn broadcast_lease(self: &Arc<Self>, gid: GroupId, lease: Lease) {
        let visit: Visit = Arc::new(move |c| {
            let l = lease.clone();
            Box::pin(async move { c.send_lease(&l).await })
        });
        self.broadcast(gid, true, visit).await;
    }

    /// Mon bail du moment (serveur prêt, sinon serveur en préparation) face aux baux des autres membres : `Some(holder)` si
    /// un autre bail l'emporte (phase, puis ascendance des versions de départ, puis plus petite clé).
    pub(super) fn arbitrate_now(&self, gid: &GroupId) -> Option<PeerKey> {
        let mine = self
            .active(gid)
            .map(|a| lock(&a.lease).clone())
            .or_else(|| lock(&self.starting).get(gid).map(|s| lock(&s.lease).clone()))?;
        let others = lock(&self.leases).active(gid, Instant::now());
        let (verdict, fork) = self.with_group(gid, |g| arbitrate_marked(&mine, &others, g.graph())).ok()?;
        if fork {
            tracing::warn!("le groupe {gid} a deux parties sur des branches différentes : la fourche sera visible");
        }
        match verdict {
            Arbitration::Yield { to } => Some(to),
            Arbitration::Keep => None,
        }
    }

    /// Phase 1 de la prise du bail : un `LeaseClaim` en parallèle à tous les membres (5 s chacun, relais compris). Rend
    /// le nombre d'acquittements (moi exclu), les conflits reçus et les membres qui n'ont pas répondu.
    pub(super) async fn claim_round(
        self: &Arc<Self>,
        gid: GroupId,
        claim: &Claim,
    ) -> (usize, Vec<ClaimConflict>, Vec<PeerKey>) {
        let Some(st) = self.state(&gid) else { return (0, Vec::new(), Vec::new()) };
        let wait = lock(&self.timings).claim;
        let mut set = tokio::task::JoinSet::new();
        for k in self.others(&st) {
            let (rt, claim) = (self.clone(), claim.clone());
            set.spawn(async move {
                let r = async {
                    let conn = tokio::time::timeout(wait, rt.connect(&k)).await.ok()?.ok()?;
                    tokio::time::timeout(wait, conn.claim_lease(&claim)).await.ok()?.ok()
                }
                .await;
                (k, r)
            });
        }
        let (mut acks, mut conflicts, mut silent) = (0, Vec::new(), Vec::new());
        while let Some(r) = set.join_next().await {
            match r {
                Ok((_, Some(ClaimReply::Ack))) => acks += 1,
                Ok((_, Some(ClaimReply::Conflict(c)))) => conflicts.push(c),
                Ok((k, None)) => silent.push(k),
                Err(_) => {}
            }
        }
        (acks, conflicts, silent)
    }

    /// Une confirmation explicite (`hearth_confirm_host`) vaut-elle encore pour ce groupe ? Elle est consommée.
    pub(super) fn take_confirmation(&self, gid: &GroupId) -> bool {
        lock(&self.confirmations).remove(gid).is_some_and(|t| t.elapsed() < HOST_CONFIRM_WINDOW)
    }

    /// La personne a confirmé « Héberger quand même » : valable [`HOST_CONFIRM_WINDOW`], pour une seule prise du bail.
    pub fn grant_confirmation(&self, gid: &GroupId) {
        lock(&self.confirmations).insert(*gid, Instant::now());
    }

    /// Une confirmation valable existe-t-elle pour ce groupe ? (Sans la consommer.)
    pub fn confirmation_pending(&self, gid: &GroupId) -> bool {
        lock(&self.confirmations).get(gid).is_some_and(|t| t.elapsed() < HOST_CONFIRM_WINDOW)
    }

    /// Fin d'une commande qui démarre le serveur : la confirmation ne survit pas, sauf si on attend seulement l'EULA (l'écran
    /// relance la commande juste après). Sans cela, un échec ou un Join laisserait une confirmation périmée servir à un clic
    /// ultérieur, sans nouvelle question.
    pub fn settle_confirmation(&self, gid: &GroupId, r: &Result<(), String>) {
        if r.as_ref().err().is_some_and(|e| e == EULA_REQUIRED) {
            return;
        }
        lock(&self.confirmations).remove(gid);
    }

    /// Un concurrent a la main : on cède. Le verrou du claim tombe ici et chez les témoins.
    pub(super) async fn cede_claim(self: &Arc<Self>, gid: GroupId, lease_id: LeaseId) {
        lock(&self.leases).unlock_claim(&gid, &lease_id);
        let visit: Visit = Arc::new(move |c| {
            Box::pin(async move { c.release_lease(&gid, lease_id, 0, ReleaseReason::Handover, None).await })
        });
        self.broadcast(gid, true, visit).await;
    }

    /// Premier temps de la prise du bail, en deux phases :
    ///
    /// 1. **Claim** : `LeaseClaim` à tous les membres joignables ; majorité stricte des membres (moi compris) = bail
    ///    **sûr**, sinon **au mieux** : sans confirmation explicite ([`HearthRuntime::grant_confirmation`]), l'erreur
    ///    [`CONFIRM_HOST`] demande la confirmation à la personne (le clic sur « Jouer » n'en tient pas lieu). Un `ClaimConflict` fait céder : on rejoint le bail
    ///    existant, ou on attend l'annonce du concurrent.
    /// 2. **Annonce** d'un bail `Starting` aux membres en ligne dès qu'on a choisi d'héberger (l'installation et le démarrage
    ///    d'un gros pack prennent des minutes), attente d'une contre-annonce, puis renouvellement tant que le serveur n'est
    ///    pas prêt.
    pub async fn begin_starting(
        self: &Arc<Self>,
        gid: GroupId,
        base: Option<(VersionId, u64)>,
    ) -> Result<Begin, String> {
        let confirmed = self.take_confirmation(&gid);
        let lease = self.new_signed_lease(gid, LeasePhase::Starting, base, new_lease_id());
        let claim = Claim::of(&lease);
        let members = self.state(&gid).map_or(1, |s| s.members.len());
        let graph = self.with_group(&gid, |g| g.graph().clone())?;
        let own = lock(&self.leases).lock_own_claim(&graph, &claim, Instant::now());
        let outcome = match own {
            Some(c) => ClaimOutcome::Conflict(c),
            None => {
                let (acks, conflicts, _silent) = self.claim_round(gid, &claim).await;
                claim_outcome(&claim, members, acks, &conflicts, &graph)
            }
        };
        match outcome {
            ClaimOutcome::Conflict(c) => {
                self.cede_claim(gid, claim.lease_id).await;
                return self.yield_to(gid, c).await;
            }
            ClaimOutcome::BestEffort { acks, needed, members } if !confirmed => {
                self.cede_claim(gid, claim.lease_id).await;
                return Err(format!("{CONFIRM_HOST}|best_effort|{acks}|{members}|{needed}"));
            }
            ClaimOutcome::BestEffort { .. } | ClaimOutcome::Safe { .. } => {}
        }
        let entry = Arc::new(StartingHost {
            lease: Mutex::new(lease.clone()),
            task: Mutex::new(None),
            fence: Mutex::new(HostFence::new(&*self.clock())),
            fenced: AtomicBool::new(false),
        });
        lock(&self.starting).insert(gid, entry.clone());
        self.broadcast_lease(gid, lease).await;
        // Mon bail est annoncé : il protège désormais lui-même, le verrou de mon claim n'a plus lieu d'être.
        lock(&self.leases).unlock_claim(&gid, &claim.lease_id);
        tokio::time::sleep(CONFLICT_WAIT).await;
        if let Some(to) = self.arbitrate_now(&gid) {
            self.end_starting(gid).await;
            return Ok(Begin::Join(to));
        }
        let (rt, e) = (self.clone(), entry.clone());
        let task = spawn(async move {
            loop {
                tokio::time::sleep(LEASE_RENEW_INTERVAL).await;
                if !rt.renew_starting(gid, &e).await {
                    break;
                }
            }
        });
        *lock(&entry.task) = Some(task);
        self.emit_state();
        Ok(Begin::Hosting)
    }

    /// Un `ClaimConflict` : un bail déjà connu se rejoint ; un claim concurrent (il annonce son bail `Starting` dans
    /// l'instant) s'attend quelques secondes, puis se rejoint.
    pub(super) async fn yield_to(self: &Arc<Self>, gid: GroupId, c: ClaimConflict) -> Result<Begin, String> {
        if c.kind == ConflictKind::Lease {
            return Ok(Begin::Join(c.holder));
        }
        let deadline = Instant::now() + CLAIM_YIELD_WAIT;
        loop {
            // Le concurrent annonce son bail à tous : le nôtre l'apprend par `on_lease`, ou par une ronde de sondage.
            if let Some(l) = lock(&self.leases).active(&gid, Instant::now()).into_iter().find(|l| l.holder != self.me) {
                return Ok(Begin::Join(l.holder));
            }
            if Instant::now() >= deadline {
                return Err(format!("{} démarre déjà la partie : réessaie dans un instant.", self.name_of(&c.holder)));
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
}
