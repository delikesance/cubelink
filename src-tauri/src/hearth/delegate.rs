//! Protocole : ce que les autres membres nous demandent.

use super::*;

impl HearthDelegate for HearthRuntime {
    fn is_friend(&self, key: &PeerKey) -> bool {
        self.enabled() && self.friends.is_friend(&key_hex(key)).unwrap_or(false)
    }

    fn group_state(&self, group: &GroupId) -> Option<GroupState> {
        // Interrupteur coupé : aucun groupe n'est visible des pairs, donc tout est refusé (`Deny`).
        if !self.enabled() {
            return None;
        }
        self.state(group)
    }

    fn ops_after(&self, group: &GroupId, after: u64, limit: usize) -> Vec<SignedOp> {
        self.with_group(group, |g| g.ops_after(after, limit)).unwrap_or_default()
    }

    fn versions_after(&self, group: &GroupId, after_number: u64, limit: usize) -> Vec<SignedVersion> {
        self.with_group(group, |g| g.versions_after(after_number, limit)).unwrap_or_default()
    }

    fn heads(&self, group: &GroupId) -> Vec<VersionId> {
        self.with_group(group, |g| g.heads()).unwrap_or_default()
    }

    fn complete_heads(&self, group: &GroupId) -> Vec<VersionId> {
        self.complete_heads_of(group)
    }

    fn lease(&self, group: &GroupId) -> Option<Lease> {
        // Un serveur prêt, sinon un serveur en préparation : un membre qui nous sonde sait qu'il y a une partie.
        self.active(group)
            .map(|a| lock(&a.lease).clone())
            .or_else(|| lock(&self.starting).get(group).map(|s| lock(&s.lease).clone()))
    }

    fn have_version(&self, group: &GroupId, version: &VersionId) -> bool {
        let coll = self.with_group(group, |g| g.graph().get(version).map(|v| v.header.collection)).ok().flatten();
        coll.is_some_and(|c| lock(&self.complete).contains(&c))
    }

    /// Une version offerte que `fetch_version` a refusée pour sa taille (`oversize`) : l'émetteur le sait tout de suite
    /// au lieu d'attendre en vain (#99). Elle redevient normale dès que la personne confirme (Jouer).
    fn refused_version(&self, _group: &GroupId, version: &VersionId) -> Option<String> {
        lock(&self.oversize).contains(version).then(|| "oversize".to_string())
    }

    fn on_status(
        &self,
        from: PeerKey,
        group: &GroupId,
        op_seq: u64,
        heads: &[VersionId],
        complete_heads: Option<&[VersionId]>,
    ) {
        // Sa version : ce qu'il peut servir en entier (un nœud ancien qui ne le dit pas : ses têtes).
        let announced = complete_heads.unwrap_or(heads);
        let latest = self
            .with_group(group, |g| announced.iter().filter_map(|h| g.graph().get(h)).map(|v| v.header.point()).max())
            .ok()
            .flatten();
        lock(&self.status)
            .insert((*group, from), MemberStatus { online: true, op_seq, latest, announced: announced.to_vec() });
        self.mark_seen(group, &from);
        let mine = self.with_group(group, |g| g.state().op_seq).unwrap_or(0);
        // Une tête inconnue ne relance le rattrapage qu'une fois par pair (sinon chaque `Hello` le relancerait sans fin
        // pour une tête qu'on n'arrive pas à obtenir).
        let fresh = self.claim_unknown(group, &from, heads);
        if op_seq > mine || fresh {
            let (rt, gid, heads) = (self.arc(), *group, heads.to_vec());
            spawn(async move {
                let _ = rt.pull_from_wanting(gid, from, &heads, fresh).await;
                rt.sync_heads(gid, Some(from)).await;
            });
        }
        self.emit_state();
    }

    fn on_lease(&self, from: PeerKey, lease: Lease) {
        let gid = lease.group_id;
        let base = lease.base_version;
        let r = self.with_group(&gid, |g| {
            let unknown_base = base.is_some_and(|b| !g.graph().contains(&b));
            (lock(&self.leases).observe(g.state(), g.graph(), &from, lease, Instant::now()), unknown_base)
        });
        let Ok((r, unknown_base)) = r else { return };
        // Une base inconnue est d'abord synchronisée (elle ne donne aucun avantage en attendant), une fois par base et par
        // pair : le bail est renouvelé toutes les quelques secondes.
        let wanted: Vec<VersionId> = base.into_iter().collect();
        if unknown_base && self.claim_unknown(&gid, &from, &wanted) {
            let rt = self.arc();
            spawn(async move {
                let _ = rt.pull_from_wanting(gid, from, &wanted, true).await;
                rt.sync_heads(gid, Some(from)).await;
            });
        }
        if matches!(r, Ok(Observed::Accepted)) {
            lock(&self.crashes).remove(&gid);
            // Je suis moi-même en train d'héberger : si ce bail gagne et que personne ne joue sur mon serveur, je cède.
            // Le bail adverse est renouvelé toutes les quelques secondes : `fenced` garantit une seule fin de partie.
            if let Some(host) = self.active(&gid).filter(|a| a.players() == 0) {
                if self.arbitrate_now(&gid).is_some() && !host.fenced.swap(true, Ordering::SeqCst) {
                    tracing::warn!(
                        "un autre bail l'emporte sur celui du groupe {gid} : ce serveur s'arrête et publie sa session"
                    );
                    let rt = self.arc();
                    // Tâche détachée : la fin de partie dure jusqu'à l'arrêt du serveur et la publication.
                    spawn(async move { rt.yield_hosting(host).await });
                }
            }
            self.emit_state();
        }
    }

    fn on_claim(&self, from: PeerKey, claim: Claim) -> Result<ClaimReply, String> {
        let gid = claim.group_id;
        // J'héberge déjà (serveur prêt ou en préparation) : mon bail est la réponse.
        if let Some(mine) = self.lease(&gid) {
            return Ok(ClaimReply::Conflict(ClaimConflict {
                kind: ConflictKind::Lease,
                holder: mine.holder,
                lease_id: mine.lease_id,
                base_version: mine.base_version,
                base_number: mine.base_number,
            }));
        }
        self.with_group(&gid, |g| lock(&self.leases).claim(g.state(), g.graph(), &from, &claim, Instant::now()))?
            .map_err(|e| e.to_string())
    }

    fn on_lease_release(
        &self,
        from: PeerKey,
        group: &GroupId,
        lease_id: LeaseId,
        last_seq: u64,
        reason: ReleaseReason,
        version: Option<VersionId>,
    ) {
        lock(&self.leases).release_lease(group, &from, &lease_id, last_seq, Instant::now());
        let gid = *group;
        if let ReleaseReason::Crashed { mod_hint } = reason {
            if last_seq > 0 {
                self.note_crash(gid, from, mod_hint);
            }
        }
        // `last_seq == 0` : un candidat qui renonce à son claim, aucune partie n'avait été annoncée.
        if let (Some(Play::Joined { holder }), Some(st)) = (self.play_of(&gid), self.state(&gid)) {
            if last_seq > 0 && holder == from && self.active(&gid).is_none() {
                self.emit_json(
                    "hearth://handover",
                    &core_lib::types::HearthHandover {
                        group_id: gid.to_hex(),
                        name: st.name.clone(),
                        from_name: self.name_of(&from),
                    },
                );
            }
        }
        if let Some(v) = version {
            let rt = self.arc();
            let wanted = [v];
            let full = self.claim_unknown(&gid, &from, &wanted);
            spawn(async move {
                let _ = rt.pull_from_wanting(gid, from, &wanted, full).await;
                rt.sync_heads(gid, Some(from)).await;
            });
        }
        self.emit_state();
    }

    fn on_invite(&self, from: PeerKey, ops: Vec<SignedOp>, key: GroupKey) -> Result<(), String> {
        let state = p2p_lib::hearth::model::replay(&ops).map_err(|e| e.to_string())?;
        let gid = state.id;
        if self.group(&gid).is_some() {
            // Un membre nous renvoie le groupe : clé renouvelée (après le retrait d'un membre). L'émetteur doit être
            // membre dans NOTRE état courant : un ami qui n'en fait pas partie ne change pas la clé d'un groupe connu.
            let (before, after) = self.with_group(&gid, |g| {
                if !g.state().is_member(&from) {
                    return Err("l'émetteur n'est pas membre du groupe".to_string());
                }
                let before = g.state().clone();
                g.append_ops(&ops).map_err(|e| e.to_string())?;
                g.set_key(key).map_err(|e| e.to_string())?;
                Ok::<_, String>((before, g.state().clone()))
            })??;
            self.after_change(&before, &after);
            return Ok(());
        }
        let now = now_secs();
        {
            // Quota : 3 invitations par ami et par 24 h (celles qui sont écartées comptent aussi).
            let mut log = lock(&self.invite_log);
            log.retain(|(_, t)| now - *t < 24 * 3600);
            if log.iter().filter(|(k, _)| *k == from).count() >= MAX_INVITES_PER_FRIEND_PER_DAY {
                return Err("trop d'invitations de ce membre aujourd'hui".into());
            }
            log.push((from, now));
        }
        {
            let mut inv = lock(&self.invites);
            inv.retain(|i| now - i.received_at < INVITE_TTL_SECS);
            // Une seule invitation par groupe : la plus récente remplace l'ancienne.
            inv.retain(|i| i.state.id != gid);
            // File pleine : la plus ancienne est évincée.
            while inv.len() >= MAX_PENDING_INVITES {
                inv.remove(0);
            }
            inv.push(PendingInvite { from, ops, key, state, received_at: now });
        }
        self.emit_invites();
        Ok(())
    }

    fn on_proposal(&self, from: PeerKey, group: &GroupId, proposal: Proposal) -> Result<(), String> {
        let status = self.with_group(group, |g| g.put_proposal(proposal, &from).map_err(|e| e.to_string()))??;
        self.after_vote(*group, status.id, status.ready);
        Ok(())
    }

    fn on_vote(&self, from: PeerKey, group: &GroupId, proposal_id: OpHash, sig: Sig) -> Result<(), String> {
        let status = self.with_group(group, |g| g.add_vote(&proposal_id, from, sig).map_err(|e| e.to_string()))??;
        self.after_vote(*group, status.id, status.ready);
        Ok(())
    }

    fn on_version_offer(&self, from: PeerKey, version: SignedVersion) -> Result<(), String> {
        let gid = version.header.group_id;
        let report = self.with_group(&gid, |g| g.add_versions(vec![version.clone()]).map_err(|e| e.to_string()))??;
        if let Some((_, why)) = report.rejected.first() {
            // Parent inconnu : on rattrape la lignée auprès de l'émetteur avant de réessayer.
            let (rt, v) = (self.arc(), version);
            let unknown_parent = why.contains("parente inconnue");
            if !unknown_parent {
                return Err(why.clone());
            }
            let wanted: Vec<VersionId> = v.header.parent.into_iter().collect();
            let full = self.claim_unknown(&gid, &from, &wanted);
            spawn(async move {
                if rt.pull_from_wanting(gid, from, &wanted, full).await.is_ok() && rt.version(&gid, &v.id()).is_some() {
                    let _ = rt.fetch_version(gid, &v, Some(from)).await;
                    rt.gc_versions(gid).await;
                }
            });
            return Ok(());
        }
        let rt = self.arc();
        spawn(async move {
            let _ = rt.fetch_version(gid, &version, Some(from)).await;
            // Une version offerte par un membre : le monde reçu, on libère les vieilles (comme après une synchro).
            rt.gc_versions(gid).await;
        });
        self.emit_state();
        Ok(())
    }
}
