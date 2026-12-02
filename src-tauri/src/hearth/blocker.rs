//! Membre absent qui bloque le groupe : bannière « Continuer sans X ».

use super::*;

impl HearthRuntime {
    /// Le membre qui bloque le groupe (bannière « Continuer sans X »), s'il y en a un.
    pub fn blocker(&self, gid: &GroupId) -> Option<PeerKey> {
        self.detail(gid).ok()?.blocker.and_then(|b| parse_key(&b.member.public_key))
    }

    /// Le monde de `v` est-il en entier dans le magasin de ce PC, même si l'ensemble en mémoire (`complete`, rempli en
    /// tâche de fond au démarrage) ne le sait pas encore ? Le note alors.
    pub async fn world_on_disk_complete(&self, v: &SignedVersion) -> bool {
        if self.world_complete(v) {
            return true;
        }
        let Ok(world) = self.world() else { return false };
        let coll = v.header.collection;
        let done = world.is_complete(&coll).await;
        if done {
            lock(&self.complete).insert(coll);
        }
        done
    }

    /// Un membre en ligne dit-il avoir le monde de `v` en entier (sonde `Have`) ?
    pub async fn online_member_has_world(self: &Arc<Self>, gid: &GroupId, v: &SignedVersion) -> bool {
        let (found, id) = (Arc::new(AtomicBool::new(false)), v.id());
        let visit: Visit = Arc::new({
            let (found, gid) = (found.clone(), *gid);
            move |c| {
                let found = found.clone();
                Box::pin(async move {
                    if c.have_version(&gid, &id).await? {
                        found.store(true, Ordering::SeqCst);
                    }
                    Ok(())
                })
            }
        });
        self.broadcast(*gid, true, visit).await;
        found.load(Ordering::SeqCst)
    }

    /// Propose de continuer sans `absent` : repart de la version la plus récente dont nous avons le monde en entier
    /// (celle de l'absent n'a en général pas de contenu chez nous). Refuse si un membre en ligne a déjà le monde de la
    /// dernière version : rien n'est bloqué, il suffit de le récupérer.
    pub async fn propose_continue(self: &Arc<Self>, gid: GroupId, absent: PeerKey) -> Result<(), String> {
        let st = self.require_state(&gid)?;
        if !st.is_member(&absent) || absent == self.me {
            return Err("ce membre ne peut pas être écarté".into());
        }
        let b = self.blocker(&gid).ok_or("personne ne bloque le groupe pour l'instant")?;
        if b != absent {
            return Err("ce membre n'est pas celui qui bloque le groupe".into());
        }
        // Une proposition identique existe déjà : on vote pour elle.
        let existing = self.with_group(&gid, |g| {
            g.proposals()
                .find(|p| matches!(&p.op, GroupOp::ContinueWithout { absent: a, .. } if *a == absent))
                .map(Proposal::id)
        })?;
        if let Some(id) = existing {
            return self.vote(gid, id).await;
        }
        let head = self.head(&gid).ok_or("aucune version connue pour repartir")?;
        // Un membre joignable a déjà le monde de la tête : on le récupère, rien n'est bloqué.
        if self.online_member_has_world(&gid, &head).await {
            let rt = self.clone();
            spawn(async move { rt.sync_heads(gid, None).await });
            return Err("un membre en ligne a déjà le monde de la dernière version : il se synchronise, réessaie dans un instant si besoin.".into());
        }
        let base = self
            .complete_head(&gid)
            .ok_or("aucune version complète sur ce PC pour repartir : le monde n'a pas encore été récupéré ici")?
            .id();
        // Dernier signe de vie de l'absent tel que nous le connaissons ; sans cela, rien n'atteste son absence.
        let seen = self
            .meta_of(&gid)
            .seen
            .get(&key_hex(&absent))
            .copied()
            .ok_or("on ne sait pas depuis quand ce membre est absent")?;
        let (absent_since, at) = (u64::try_from(seen).unwrap_or(0), u64::try_from(now_secs()).unwrap_or(0));
        self.propose(gid, GroupOp::ContinueWithout { absent, base_version: base, absent_since, at }).await
    }
}

/// Nombre de jours d'absence de l'auteur de la version la plus récente, s'il bloque le groupe : un autre membre,
/// actuellement dans le groupe, pas revenu depuis `CONTINUE_AFTER_DAYS` jours au moins, et dont la version n'est pas
/// déjà complète sur ce PC (sinon son absence ne bloque rien : on a le monde, on peut y jouer).
pub(super) fn blocking_days(
    author_is_me: bool,
    is_member: bool,
    unseen_days: Option<u32>,
    head_complete: bool,
) -> Option<u32> {
    let days = unseen_days?;
    (!author_is_me && is_member && !head_complete && days >= CONTINUE_AFTER_DAYS).then_some(days)
}
