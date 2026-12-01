//! Synchronisation : récupération des opérations et des versions du monde.

use super::*;

impl HearthRuntime {
    /// Les versions que `key` a dit pouvoir servir en entier à sa dernière réponse.
    pub fn announced_by(&self, gid: &GroupId, key: &PeerKey) -> Vec<VersionId> {
        lock(&self.status).get(&(*gid, *key)).map(|s| s.announced.clone()).unwrap_or_default()
    }

    /// Reprend auprès de `key` les opérations et les versions qui nous manquent.
    pub async fn pull_from(self: &Arc<Self>, gid: GroupId, key: PeerKey) -> Result<(), String> {
        self.pull_from_wanting(gid, key, &[], false).await
    }

    /// Les têtes de `wanted` qu'on ne connaît pas encore, et si c'est la première fois qu'on les demande à `key`
    /// (alors le rattrapage peut aller jusqu'au repli complet de [`Self::pull_from_wanting`]).
    pub(super) fn claim_unknown(&self, gid: &GroupId, key: &PeerKey, wanted: &[VersionId]) -> bool {
        let unknown: BTreeSet<VersionId> = self
            .with_group(gid, |g| wanted.iter().filter(|h| !g.graph().contains(h)).copied().collect())
            .unwrap_or_default();
        lock(&self.unknown_tried).claim((*gid, *key), &unknown)
    }

    /// Comme [`Self::pull_from`], en visant les têtes `wanted` : le seuil de numéro de `GetVersions` vient de nos
    /// versions, alors qu'une branche basse (n° 31 à 33 quand le groupe est à la n° 50) est sous ce seuil. Avec `full`,
    /// si une tête voulue reste hors d'atteinte on redemande tous les en-têtes (voir `fetch_versions_reaching`).
    pub async fn pull_from_wanting(
        self: &Arc<Self>,
        gid: GroupId,
        key: PeerKey,
        wanted: &[VersionId],
        full: bool,
    ) -> Result<(), String> {
        let r = self.pull_inner(gid, key, wanted, full).await;
        if r.is_err() {
            // Rien n'a abouti : la prochaine occasion retentera.
            lock(&self.unknown_tried).forget(&(gid, key));
        }
        r
    }

    pub(super) async fn pull_inner(
        self: &Arc<Self>,
        gid: GroupId,
        key: PeerKey,
        wanted: &[VersionId],
        full: bool,
    ) -> Result<(), String> {
        let conn = self.connect(&key).await?;
        let seq = self.with_group(&gid, |g| g.state().op_seq)?;
        let ops = conn.fetch_ops(&gid, seq).await.map_err(|e| e.to_string())?;
        self.apply_ops(gid, &ops)?;
        let after = self.with_group(&gid, |g| g.graph().iter().map(|(_, v)| v.header.number).max().unwrap_or(0))?;
        let known = |id: &VersionId| self.with_group(&gid, |g| g.graph().contains(id)).unwrap_or(false);
        let vs = conn
            .fetch_versions_reaching(&gid, after.saturating_sub(1), wanted, known, full)
            .await
            .map_err(|e| e.to_string())?;
        self.with_group(&gid, |g| g.add_versions(vs).map(|_| ()).map_err(|e| e.to_string()))??;
        self.emit_state();
        Ok(())
    }

    /// Applique des opérations reçues et en tire les conséquences (accès du tunnel, départ forcé, bail annulé).
    pub(super) fn apply_ops(&self, gid: GroupId, ops: &[SignedOp]) -> Result<(), String> {
        if ops.is_empty() {
            return Ok(());
        }
        let (before, after) = self.with_group(&gid, |g| {
            let before = g.state().clone();
            g.append_ops(ops).map(|_| (before, g.state().clone())).map_err(|e| e.to_string())
        })??;
        // Qui peut signer a peut-être changé : une tête écartée jusque-là mérite un nouvel essai.
        lock(&self.unknown_tried).forget_group(&gid);
        self.after_change(&before, &after);
        if ops.iter().any(|o| matches!(o.op, GroupOp::Leave)) && before.members != after.members {
            self.after_leave(&after);
        }
        Ok(())
    }

    /// Un membre est parti : la clé du groupe change. Un seul membre s'en charge (le plus petit identifiant parmi ceux qui
    /// restent), pour que deux membres ne génèrent pas deux clés différentes.
    pub(super) fn after_leave(&self, after: &GroupState) {
        if after.members.iter().min() == Some(&self.me) {
            let (rt, gid) = (self.arc(), after.id);
            spawn(async move { rt.rotate_key(gid).await });
        }
    }

    pub(super) fn after_change(&self, before: &GroupState, after: &GroupState) {
        let gid = after.id;
        if self.active(&gid).is_some() {
            self.access.allow_members(gid, after.members.iter().copied().filter(|k| *k != self.me));
            for gone in before.members.difference(&after.members) {
                self.access.revoke_member(&gid, gone);
            }
        }
        for c in after.continuations.iter().skip(before.continuations.len()) {
            lock(&self.leases).revoke(&gid, &c.absent);
        }
        if !after.is_member(&self.me) {
            // Retiré du groupe : on l'oublie ici (le monde copié reste dans les sauvegardes de l'utilisateur).
            let _ = self.forget_group(&gid);
        }
        self.emit_state();
    }

    /// Cherche, chez les membres en ligne, les mondes des têtes qu'on n'a pas en entier (synchro de fond).
    pub async fn sync_heads(self: &Arc<Self>, gid: GroupId, prefer: Option<PeerKey>) {
        if !self.enabled() {
            return;
        }
        if self.active(&gid).is_some() || lock(&self.fetching).contains_key(&gid) {
            return;
        }
        let Some(heads) = self.heads_of(&gid) else { return };
        for v in heads {
            if let Err(e) = self.fetch_version(gid, &v, prefer).await {
                tracing::warn!("synchro du groupe {gid} : {e}");
                break;
            }
        }
        // Un membre qui ne fait que rejoindre reçoit toutes les versions : c'est ici, après chaque synchro (sonde, Hello,
        // rattrapage), qu'il libère les mondes des vieilles, comme l'hôte le fait à la fin d'une partie.
        self.gc_versions(gid).await;
    }

    /// Rapatrie le monde d'une version (sans l'écrire sur le disque de jeu). Sans effet s'il est déjà là.
    pub async fn fetch_version(
        self: &Arc<Self>,
        gid: GroupId,
        v: &SignedVersion,
        prefer: Option<PeerKey>,
    ) -> Result<(), String> {
        self.fetch_version_as(gid, v, prefer, false).await
    }

    /// Comme [`HearthRuntime::fetch_version`], pour une action explicite de la personne (Jouer) : une version dont la
    /// taille dépasse le seuil de croissance, déjà signalée par un premier refus, est alors téléchargée. L'espace
    /// disque, lui, n'est jamais contourné.
    pub async fn fetch_version_user(
        self: &Arc<Self>,
        gid: GroupId,
        v: &SignedVersion,
        prefer: Option<PeerKey>,
    ) -> Result<(), String> {
        let confirmed = lock(&self.oversize).contains(&v.id());
        self.fetch_version_as(gid, v, prefer, confirmed).await
    }

    pub(super) async fn fetch_version_as(
        self: &Arc<Self>,
        gid: GroupId,
        v: &SignedVersion,
        prefer: Option<PeerKey>,
        confirmed: bool,
    ) -> Result<(), String> {
        let coll = v.header.collection;
        if lock(&self.complete).contains(&coll) {
            return Ok(());
        }
        let world = self.world()?.clone();
        if world.is_complete(&coll).await {
            let _ = world.adopt(&gid, &coll).await;
            lock(&self.complete).insert(coll);
            return Ok(());
        }
        // Garde-fou de croissance AVANT tout le reste (présence, rapatriement déjà en cours) : le refus ne dépend ni du
        // réseau ni d'un autre téléchargement, et l'émetteur le lit tout de suite (`refused_version`, #99).
        let previous_total = v.header.parent.and_then(|p| self.version(&gid, &p)).map(|p| p.header.total_size);
        let growth = FetchOptions { previous_total, confirmed, ..FetchOptions::default() };
        if let Err(SyncError::Oversize { expected, previous }) = check_incoming(v.header.total_size, &growth) {
            return Err(self.oversize_refusal(v, expected, previous));
        }
        let addrs = self.online_addrs(&gid, prefer);
        if addrs.is_empty() {
            return Err(NO_MEMBER_ONLINE.into());
        }
        {
            let mut f = lock(&self.fetching);
            if f.contains_key(&gid) {
                return Err("une mise à jour du monde est déjà en cours".into());
            }
            f.insert(gid, 0);
        }
        self.emit_state();
        let (rt, total) = (self.clone(), v.header.total_size.max(1));
        let on_progress: Arc<dyn Fn(u64) + Send + Sync> = Arc::new(move |bytes| {
            let pct = (bytes.saturating_mul(100) / total).min(99) as u8;
            let changed = {
                let mut f = lock(&rt.fetching);
                match f.get_mut(&gid) {
                    Some(p) if *p != pct => {
                        *p = pct;
                        true
                    }
                    _ => false,
                }
            };
            if changed {
                rt.emit_state();
            }
        });
        let net = self.net()?;
        // Garde-fous avant le premier octet : une grande `total_size` ne coûte à l'émetteur que sa signature.
        let opts = FetchOptions {
            on_progress: Some(on_progress),
            previous_total,
            confirmed,
            free_bytes: core_lib::disk::free_space(&self.root),
            ..FetchOptions::default()
        };
        let res = world.fetch(&net.endpoint, &gid, &addrs, &coll, v.header.total_size, &opts).await;
        lock(&self.fetching).remove(&gid);
        let out = match res {
            Ok(_) => {
                lock(&self.complete).insert(coll);
                lock(&self.oversize).remove(&v.id());
                self.refresh_group_bytes(gid).await;
                Ok(())
            }
            Err(SyncError::Oversize { expected, previous }) => Err(self.oversize_refusal(v, expected, previous)),
            Err(e) => Err(e.to_string()),
        };
        self.emit_state();
        out
    }

    /// Retient qu'on refuse cette version (trop grosse d'un coup) et rend le message pour la personne.
    pub(super) fn oversize_refusal(&self, v: &SignedVersion, expected: u64, previous: u64) -> String {
        lock(&self.oversize).insert(v.id());
        format!(
            "La partie de {} fait {} contre {} avant. Elle n'est pas téléchargée toute seule : relance Jouer si tu veux la récupérer quand même.",
            self.name_of(&v.header.author),
            human_size(expected),
            human_size(previous),
        )
    }

    /// Fait le point sur ce qu'on a déjà en entier (démarrage).
    pub(super) async fn scan_complete(self: &Arc<Self>) {
        let Ok(world) = self.world() else { return };
        for gid in self.group_ids() {
            let colls: Vec<[u8; 32]> = self
                .with_group(&gid, |g| g.graph().iter().map(|(_, v)| v.header.collection).collect())
                .unwrap_or_default();
            for c in colls {
                if world.is_complete(&c).await {
                    lock(&self.complete).insert(c);
                }
            }
            // À l'ouverture de l'application : ce qu'un ancien Cubelink a laissé s'accumuler est libéré, et la place
            // prise est mesurée une première fois.
            self.gc_versions(gid).await;
        }
        self.complete_scanned.store(true, Ordering::SeqCst);
        self.emit_state();
    }

    /// Comme [`Self::world_complete`], mais tant que l'inventaire du démarrage n'est pas fini, regarde aussi le magasin :
    /// l'export proposé juste après le lancement ne doit pas échouer sur un monde qui est bien là.
    pub(super) async fn world_complete_now(&self, v: &SignedVersion) -> bool {
        if self.world_complete(v) {
            return true;
        }
        !self.complete_scanned.load(Ordering::SeqCst) && self.world_on_disk_complete(v).await
    }

    pub(super) fn start_background(self: &Arc<Self>) {
        let rt = self.clone();
        let probe = spawn(async move {
            rt.scan_complete().await;
            loop {
                rt.probe_all().await;
                tokio::time::sleep(PROBE_INTERVAL).await;
            }
        });
        lock(&self.background).push(probe);
        let rt = self.clone();
        let reach: Arc<dyn Fn() -> Vec<Arc<dyn Replica>> + Send + Sync> = Arc::new(move || rt.reachable_replicas());
        // Quorum de la file : `min(2, autres membres)` accusés par version (#99).
        let weak = Arc::downgrade(self);
        self.outbox.set_others(Arc::new(move |gid| {
            weak.upgrade().and_then(|rt| rt.state(gid).map(|st| rt.others(&st).len())).unwrap_or(1)
        }));
        // Un accusé d'un membre qui a quitté le groupe depuis ne compte plus pour le quorum.
        let weak = Arc::downgrade(self);
        self.outbox.set_members(Arc::new(move |gid, key| {
            weak.upgrade()
                .and_then(|rt| rt.state(gid).map(|st| rt.others(&st).iter().any(|k| key_hex(k) == key)))
                .unwrap_or(true)
        }));
        // Les versions abandonnées ou refusées sont rejouées une fois par démarrage : un ami a pu confirmer entre-temps.
        self.outbox.retry_failed();
        *lock(&self.drain) = Some(self.outbox.spawn_drain_loop(reach, Duration::from_secs(30)));
    }

    /// Les membres joignables, comme cibles de la file d'envoi.
    pub(super) fn reachable_replicas(&self) -> Vec<Arc<dyn Replica>> {
        if !self.enabled() {
            return Vec::new();
        }
        let Ok(net) = self.net() else { return Vec::new() };
        let mut by_key: BTreeMap<PeerKey, BTreeSet<GroupId>> = BTreeMap::new();
        for gid in self.group_ids() {
            let Some(st) = self.state(&gid) else { continue };
            for k in self.others(&st).into_iter().filter(|k| self.is_online(&gid, k)) {
                by_key.entry(k).or_default().insert(gid);
            }
        }
        by_key
            .into_iter()
            .filter_map(|(k, groups)| {
                let addr = (net.addr_of)(&k)?;
                Some(Arc::new(MemberReplica::new(net.endpoint.clone(), addr, groups)) as Arc<dyn Replica>)
            })
            .collect()
    }
}
