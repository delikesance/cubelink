//! Connexions aux pairs, diffusion et sonde de joignabilité.

use super::*;

pub(super) type Visit = Arc<dyn Fn(Arc<HearthConn>) -> BoxFut<'static, Result<(), NetError>> + Send + Sync>;

impl HearthRuntime {
    pub(super) async fn connect(&self, key: &PeerKey) -> Result<HearthConn, String> {
        let net = self.net()?;
        let addr = (net.addr_of)(key).ok_or("clé de membre invalide")?;
        HearthConn::connect(&net.endpoint, addr).await.map_err(|e| e.to_string())
    }

    /// Adresses des membres en ligne (autres que nous), pour rapatrier un monde.
    pub(super) fn online_addrs(&self, gid: &GroupId, prefer: Option<PeerKey>) -> Vec<EndpointAddr> {
        let (Some(st), Ok(net)) = (self.state(gid), self.net()) else { return Vec::new() };
        let mut keys: Vec<PeerKey> = self.others(&st).into_iter().filter(|k| self.is_online(gid, k)).collect();
        if let Some(p) = prefer {
            if let Some(i) = keys.iter().position(|k| *k == p) {
                keys.swap(0, i);
            } else if st.is_member(&p) {
                keys.insert(0, p);
            }
        }
        keys.iter().filter_map(|k| (net.addr_of)(k)).collect()
    }

    /// Exécute `f` auprès des autres membres (ceux en ligne seulement si `only_online`). Rend le nombre de succès.
    pub async fn broadcast(self: &Arc<Self>, gid: GroupId, only_online: bool, f: Visit) -> usize {
        let Some(st) = self.state(&gid) else { return 0 };
        let wait = lock(&self.timings).broadcast;
        let mut set = tokio::task::JoinSet::new();
        for k in self.others(&st).into_iter().filter(|k| !only_online || self.is_online(&gid, k)) {
            let (rt, f) = (self.clone(), f.clone());
            set.spawn(async move {
                let conn = tokio::time::timeout(wait, rt.connect(&k)).await.ok()?.ok()?;
                tokio::time::timeout(wait, f(Arc::new(conn))).await.ok()?.ok()
            });
        }
        let mut ok = 0;
        while let Some(r) = set.join_next().await {
            if matches!(r, Ok(Some(()))) {
                ok += 1;
            }
        }
        ok
    }

    /// Sonde tous les membres d'un groupe (état, chaîne, versions, bail). Une sonde à la fois par groupe.
    pub fn probe_group(self: &Arc<Self>, gid: GroupId) -> BoxFut<'static, ()> {
        // Futur boxé : une sonde peut déclencher une proposition, qui en finalisant relance une sonde (récursion asynchrone).
        let rt = self.clone();
        Box::pin(async move { rt.probe_group_inner(gid).await })
    }

    pub(super) async fn probe_group_inner(self: &Arc<Self>, gid: GroupId) {
        if !self.enabled() {
            return;
        }
        if lock(&self.probing).contains(&gid) {
            // Une sonde tourne déjà : on attend son résultat plutôt que de décider sur un état périmé.
            self.wait_probe_free(&gid).await;
            return;
        }
        let _ = self.run_probe(gid).await;
    }

    pub(super) async fn wait_probe_free(&self, gid: &GroupId) {
        for _ in 0..300 {
            if !lock(&self.probing).contains(gid) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Ronde de sondage complète avant une décision : un `Hello` en parallèle à **tous** les membres (connexion et
    /// réponse en [`ROUND_HELLO_TIMEOUT`] chacun), puis le rattrapage des opérations et des versions. Rend qui a répondu
    /// (avec sa version la plus avancée) et qui est injoignable : `decide` ne se fie jamais au seul cache. Si une sonde de
    /// fond tourne déjà, on attend qu'elle finisse et on fait **notre** ronde.
    pub async fn probe_round(self: &Arc<Self>, gid: GroupId) -> ProbeRound {
        loop {
            self.wait_probe_free(&gid).await;
            if lock(&self.probing).insert(gid) {
                break;
            }
        }
        self.run_probe_guarded(gid).await
    }

    pub(super) async fn run_probe(self: &Arc<Self>, gid: GroupId) -> ProbeRound {
        if !lock(&self.probing).insert(gid) {
            return ProbeRound::default();
        }
        self.run_probe_guarded(gid).await
    }

    /// Le verrou `probing` du groupe est pris par l'appelant ; il est relâché ici.
    pub(super) async fn run_probe_guarded(self: &Arc<Self>, gid: GroupId) -> ProbeRound {
        let started = Instant::now();
        let mut round = ProbeRound::default();
        if let Some(st) = self.state(&gid) {
            let mut set = tokio::task::JoinSet::new();
            for k in self.others(&st) {
                let rt = self.clone();
                set.spawn(async move { (k, rt.probe_member(gid, k).await) });
            }
            while let Some(r) = set.join_next().await {
                let Ok((k, ok)) = r else { continue };
                if ok {
                    let latest = lock(&self.status).get(&(gid, k)).and_then(|s| s.latest);
                    round.answers.push(OnlineMember { key: k, latest });
                } else {
                    round.unreachable.push(k);
                }
            }
        }
        round.answers.sort_by_key(|m| m.key);
        round.unreachable.sort();
        round.elapsed = started.elapsed();
        lock(&self.probing).remove(&gid);
        self.save_meta();
        self.outbox.wake();
        self.emit_state();
        let rt = self.clone();
        spawn(async move {
            rt.maybe_take_over(gid).await;
            rt.sync_heads(gid, None).await;
        });
        round
    }

    /// Le créateur a été écarté il y a plus de 30 jours (`ContinueWithout`) et le groupe est toujours gouverné par lui :
    /// le plus petit des autres membres propose de passer à la majorité (les autres votent depuis la page du serveur). Une
    /// seule proposition à la fois, et jamais quand le créateur est de retour.
    pub(super) async fn maybe_take_over(self: &Arc<Self>, gid: GroupId) {
        if !self.enabled() {
            return;
        }
        let Some(st) = self.state(&gid) else { return };
        if st.governance != p2p_lib::hearth::model::Governance::Creator
            || st.creator == self.me
            || !st.is_member(&self.me)
        {
            return;
        }
        let now = u64::try_from(now_secs()).unwrap_or(0);
        if !st.creator_dormant(now) || self.is_online(&gid, &st.creator) {
            return;
        }
        if st.members.iter().filter(|k| **k != st.creator).min() != Some(&self.me) {
            return;
        }
        let open = self
            .with_group(&gid, |g| g.proposals().any(|p| matches!(p.op, GroupOp::SetGovernance { .. })))
            .unwrap_or(true);
        if !open {
            let _ = self.propose(gid, GroupOp::SetGovernance { at: now }).await;
        }
    }

    pub async fn probe_all(self: &Arc<Self>) {
        if !self.enabled() {
            return;
        }
        for gid in self.group_ids() {
            self.probe_group(gid).await;
        }
    }

    pub(super) async fn probe_member(self: &Arc<Self>, gid: GroupId, key: PeerKey) -> bool {
        let r = tokio::time::timeout(PROBE_TIMEOUT * 2, self.probe_inner(gid, key)).await;
        let ok = matches!(r, Ok(Ok(())));
        if !ok {
            lock(&self.status).entry((gid, key)).or_default().online = false;
            lock(&self.unknown_tried).forget(&(gid, key));
        }
        ok
    }

    pub(super) async fn probe_inner(self: &Arc<Self>, gid: GroupId, key: PeerKey) -> Result<(), String> {
        if !self.enabled() {
            return Err("Hearth est coupé".into());
        }
        if self.meta_of(&gid).invite_pending.contains(&key_hex(&key)) {
            // Sans effet tant que l'invité n'est pas joignable : on retentera à la prochaine sonde.
            if self.send_group_invite(gid, key).await.is_ok() {
                self.update_meta(&gid, |m| {
                    m.invite_pending.remove(&key_hex(&key));
                });
            }
        }
        let (seq, heads) = self.with_group(&gid, |g| (g.state().op_seq, g.heads()))?;
        let complete = self.complete_heads_of(&gid);
        // Connexion et `Hello` : 4 s au plus en production (le rattrapage qui suit a son propre délai).
        let hello_timeout = lock(&self.timings).round_hello;
        let (conn, st) = tokio::time::timeout(hello_timeout, async {
            let conn = self.connect(&key).await?;
            let st = conn.hello_with(&gid, seq, &heads, Some(&complete)).await.map_err(|e| e.to_string())?;
            Ok::<_, String>((conn, st))
        })
        .await
        .map_err(|_| "délai dépassé".to_string())??;
        if st.op_seq > seq {
            let ops = conn.fetch_ops(&gid, seq).await.map_err(|e| e.to_string())?;
            self.apply_ops(gid, &ops)?;
        }
        let missing = self.claim_unknown(&gid, &key, &st.heads);
        if self.with_group(&gid, |g| st.heads.iter().any(|h| !g.graph().contains(h)))? {
            let after = self.with_group(&gid, |g| {
                g.heads().iter().filter_map(|h| g.graph().get(h)).map(|v| v.header.number).min().unwrap_or(0)
            })?;
            let known = |id: &VersionId| self.with_group(&gid, |g| g.graph().contains(id)).unwrap_or(false);
            let vs = conn
                .fetch_versions_reaching(&gid, after.saturating_sub(1), &st.heads, known, missing)
                .await
                .map_err(|e| e.to_string())?;
            self.with_group(&gid, |g| g.add_versions(vs).map(|_| ()).map_err(|e| e.to_string()))??;
        }
        // Sa version = ce qu'il peut servir en entier : un en-tête sans contenu ne dit pas qu'il est « à jour ».
        let latest = self.with_group(&gid, |g| {
            st.announced().iter().filter_map(|h| g.graph().get(h)).map(|v| v.header.point()).max()
        })?;
        lock(&self.status).insert(
            (gid, key),
            MemberStatus { online: true, op_seq: st.op_seq, latest, announced: st.announced().to_vec() },
        );
        self.mark_seen(&gid, &key);
        match st.lease {
            Some(l) if l.holder == key => {
                // Seul le titulaire annonce son propre bail : le bail d'un tiers rapporté par un membre n'est pas cru.
                let _ = self
                    .with_group(&gid, |g| lock(&self.leases).observe(g.state(), g.graph(), &key, l, Instant::now()));
            }
            // Le membre répond et n'héberge rien : le bail qu'on gardait de lui est périmé (fin de partie dont le
            // `LeaseRelease` s'est perdu). Sans cela il expirerait en « partie mal terminée » alors qu'il est en ligne.
            None => {
                if lock(&self.leases).release(&gid, &key) {
                    self.emit_state();
                }
            }
            Some(_) => {}
        }
        Ok(())
    }
}
