//! Gouvernance : propositions, votes et application des opérations.

use super::*;

impl HearthRuntime {
    /// Propose une opération (ou l'applique tout de suite si ma voix suffit).
    pub async fn propose(self: &Arc<Self>, gid: GroupId, op: GroupOp) -> Result<(), String> {
        self.propose_inner(gid, op).await.map_err(|e| e.to_string())
    }

    /// Quitte le groupe : refuse si je suis le dernier membre, sinon propose `Leave` en distinguant l'échec « personne
    /// joignable » (le départ n'est pas annoncé, mais rien n'est perdu) des autres erreurs.
    pub async fn propose_leave(self: &Arc<Self>, gid: GroupId) -> Result<(), LeaveError> {
        if self.state(&gid).is_some_and(|s| s.members.len() <= 1) {
            return Err(LeaveError::LastMember);
        }
        self.propose_inner(gid, GroupOp::Leave).await.map_err(|e| match e {
            ProposeErr::Unreachable => LeaveError::Unreachable,
            ProposeErr::Msg(m) => LeaveError::Other(m),
        })
    }

    pub(super) async fn propose_inner(self: &Arc<Self>, gid: GroupId, op: GroupOp) -> Result<(), ProposeErr> {
        let leaving = matches!(op, GroupOp::Leave);
        self.check_continue_vote(&gid, &op)?;
        let (p, status) = self.with_group(&gid, |g| {
            g.check_continue_base(&op, true, Some(&|v| self.world_complete(v))).map_err(|e| e.to_string())?;
            let mut p = Proposal::new(g.state(), op).map_err(|e| e.to_string())?;
            p.vote(g.state(), &*self.identity).map_err(|e| e.to_string())?;
            let status = g.put_proposal(p.clone(), &self.me).map_err(|e| e.to_string())?;
            Ok::<_, String>((p, status))
        })??;
        let visit: Visit = Arc::new({
            let p = p.clone();
            move |c| {
                let p = p.clone();
                Box::pin(async move { c.propose(&gid, &p).await })
            }
        });
        if status.ready {
            if leaving {
                // Mon départ doit parvenir à au moins un membre AVANT que j'oublie le groupe : une fois parti, je ne
                // peux plus servir la chaîne, et les autres me compteraient pour toujours dans leurs quorums.
                let others = self.state(&gid).map_or(0, |s| self.others(&s).len());
                if others > 0 && self.broadcast(gid, false, visit).await == 0 {
                    return Err(ProposeErr::Unreachable);
                }
            }
            return self.finalize(gid, status.id).await.map_err(ProposeErr::Msg);
        }
        self.broadcast(gid, true, visit).await;
        self.emit_state();
        Ok(())
    }

    /// Propose un nouveau modpack pour le groupe. L'instance `instance_id` ne devient l'instance liée qu'une fois
    /// l'opération `PackUpdate` appliquée (tout de suite si ma voix suffit, sinon au vote qui atteint le quota).
    pub async fn propose_pack_update(
        self: &Arc<Self>,
        gid: GroupId,
        pack: PackPin,
        instance_id: &str,
    ) -> Result<(), String> {
        let hash = pack.manifest_hash.clone();
        self.update_meta(&gid, |m| m.pending_pack = Some((hash.clone(), instance_id.to_string())));
        let r = self.propose(gid, GroupOp::PackUpdate { pack }).await;
        if r.is_err() {
            self.update_meta(&gid, |m| {
                if m.pending_pack.as_ref().is_some_and(|(h, _)| *h == hash) {
                    m.pending_pack = None;
                }
            });
        }
        r
    }

    /// Règles locales avant de signer un `ContinueWithout` : le membre écarté ne doit pas avoir donné signe de vie depuis
    /// 7 jours (nous ne l'avons pas vu, il n'est pas en ligne), et l'heure de décision ne vient pas du futur.
    pub(super) fn check_continue_vote(&self, gid: &GroupId, op: &GroupOp) -> Result<(), String> {
        if let GroupOp::SetGovernance { .. } = op {
            // Le créateur écarté est revenu : on ne lui prend pas la main (il peut aussi la céder lui-même).
            let creator = self.state(gid).map(|s| s.creator);
            return match creator {
                Some(c) if c != self.me && self.is_online(gid, &c) => {
                    Err(format!("{} est de retour : le groupe n'a plus à décider sans lui.", self.name_of(&c)))
                }
                _ => Ok(()),
            };
        }
        let GroupOp::ContinueWithout { absent, at, .. } = op else { return Ok(()) };
        let name = self.name_of(absent);
        if self.is_online(gid, absent) {
            return Err(format!("{name} est en ligne : on ne continue pas sans lui."));
        }
        let now = now_secs();
        let seen = self.meta_of(gid).seen.get(&key_hex(absent)).copied();
        if seen.is_some_and(|t| now - t < CONTINUE_AFTER_DAYS as i64 * 86_400) {
            return Err(format!("{name} a donné signe de vie il y a moins de {CONTINUE_AFTER_DAYS} jours : on ne continue pas sans lui."));
        }
        if i64::try_from(*at).map_or(true, |a| a > now + 86_400) {
            return Err(
                "la date de décision de cette proposition est dans le futur : l'horloge de son auteur est fausse"
                    .into(),
            );
        }
        Ok(())
    }

    /// Mon vote sur une proposition en attente.
    pub async fn vote(self: &Arc<Self>, gid: GroupId, id: OpHash) -> Result<(), String> {
        let (sig, status) = self.with_group(&gid, |g| {
            let p = g.proposal(&id).ok_or("cette proposition n'existe plus")?.clone();
            self.check_continue_vote(&gid, &p.op)?;
            g.check_continue_base(&p.op, true, Some(&|v| self.world_complete(v))).map_err(|e| e.to_string())?;
            let sig = p.sign(&*self.identity);
            let status = g.add_vote(&id, self.me, sig).map_err(|e| e.to_string())?;
            Ok::<_, String>((sig, status))
        })??;
        if status.ready {
            return self.finalize(gid, id).await;
        }
        let visit: Visit = Arc::new(move |c| Box::pin(async move { c.vote(&gid, id, sig).await }));
        self.broadcast(gid, true, visit).await;
        self.emit_state();
        Ok(())
    }

    pub(super) fn after_vote(&self, gid: GroupId, id: OpHash, ready: bool) {
        self.emit_state();
        if ready {
            let rt = self.arc();
            spawn(async move {
                let _ = rt.finalize(gid, id).await;
            });
        }
    }

    /// La proposition a son quota de voix : elle devient une opération de la chaîne.
    pub(super) async fn finalize(self: &Arc<Self>, gid: GroupId, id: OpHash) -> Result<(), String> {
        let (op, before, after) = self
            .with_group(&gid, |g| {
                let before = g.state().clone();
                let op = match g.finalize(&id) {
                    Ok(op) => op,
                    // Un autre chemin (vote reçu en même temps) l'a déjà finalisée.
                    Err(p2p_lib::hearth::store::StoreError::UnknownProposal) => return Ok(None),
                    Err(e) => return Err(e.to_string()),
                };
                Ok::<_, String>(Some((op, before, g.state().clone())))
            })??
            .map_or((None, None, None), |(o, b, a)| (Some(o), Some(b), Some(a)));
        let (Some(op), Some(before), Some(after)) = (op, before, after) else { return Ok(()) };
        self.after_change(&before, &after);
        match &op.op {
            GroupOp::AddMember { key } => {
                self.update_meta(&gid, |m| {
                    m.invite_pending.insert(key_hex(key));
                });
                let rt = self.clone();
                spawn(async move {
                    rt.send_pending_invites(gid).await;
                });
            }
            GroupOp::RemoveMember { key } => {
                lock(&self.status).remove(&(gid, *key));
                self.access.revoke_member(&gid, key);
                self.rotate_key(gid).await;
            }
            GroupOp::Leave => self.after_leave(&after),
            GroupOp::PackUpdate { pack } => {
                let wanted = self.meta_of(&gid).pending_pack.filter(|(h, _)| *h == pack.manifest_hash);
                if let Some((_, instance)) = wanted {
                    self.update_meta(&gid, |m| m.pending_pack = None);
                    self.set_instance(&gid, Some(instance));
                }
            }
            _ => {}
        }
        // Les autres membres rattrapent la chaîne au prochain échange.
        let rt = self.clone();
        spawn(async move { rt.probe_group(gid).await });
        Ok(())
    }

    /// Nouvelle clé de groupe après le retrait d'un membre, transmise aux membres restants.
    pub(super) async fn rotate_key(self: &Arc<Self>, gid: GroupId) {
        let Ok(new) = Ok::<_, ()>(GroupKey::random()) else { return };
        let Ok((ops, st)) = self.with_group(&gid, |g| {
            let _ = g.set_key(new.clone());
            (g.ops().to_vec(), g.state().clone())
        }) else {
            return;
        };
        for k in self.others(&st) {
            if let Ok(conn) = self.connect(&k).await {
                let _ = conn.send_invite(&ops, &new).await;
            }
        }
    }
}
