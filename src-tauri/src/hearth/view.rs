//! Cartes et page détaillée d'un groupe pour l'interface.

use super::*;

fn loader_name(l: &LoaderSpec) -> String {
    format!("{:?}", l.loader).to_lowercase()
}

impl HearthRuntime {
    pub fn emit_state(&self) {
        self.emit_json("hearth://state", &self.cards());
    }

    /// Le dossier `mods` de l'instance contient Simple Voice Chat (ou un addon), repéré sur le nom des jars : le serveur
    /// du groupe ne le charge pas (§ 6.7). Le cache est par dossier et date de modification, la carte est recalculée souvent.
    pub(super) fn pack_has_voice_chat(&self, instance_id: &str) -> bool {
        let Ok(dir) = self.instances.game_dir(instance_id) else { return false };
        let mods = dir.join("mods");
        let stamp = std::fs::metadata(&mods).and_then(|m| m.modified()).ok();
        let mut cache = lock(&self.voice_cache);
        if let Some((s, v)) = cache.get(instance_id) {
            if *s == stamp {
                return *v;
            }
        }
        let found = std::fs::read_dir(&mods)
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .any(|e| core_lib::hearth::netguard::is_voice_chat_file(&e.file_name().to_string_lossy()))
            })
            .unwrap_or(false);
        cache.insert(instance_id.to_string(), (stamp, found));
        found
    }

    pub fn cards(&self) -> Vec<HearthCard> {
        let mut v: Vec<HearthCard> = self.group_ids().iter().filter_map(|g| self.card(g)).collect();
        v.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));
        v
    }

    pub fn card(&self, gid: &GroupId) -> Option<HearthCard> {
        let st = self.state(gid)?;
        let heads = self.heads_of(gid).unwrap_or_default();
        let instance_id = self.instance_of(gid);
        let online: Vec<HearthMemberLite> =
            self.others(&st).iter().filter(|k| self.is_online(gid, k)).map(|k| self.lite(&st, k)).collect();
        let mut card = HearthCard {
            id: gid.to_hex(),
            name: st.name.clone(),
            minecraft: st.pack.minecraft.clone(),
            loader: loader_name(&st.pack.loader),
            state: HearthStateKind::Idle,
            host: None,
            players: 0,
            progress: None,
            step: None,
            step_index: None,
            step_count: 0,
            unclean: None,
            members_online: online.clone(),
            members_total: st.members.len() as u32,
            is_creator: st.creator == self.me,
            can_host: instance_id.is_some(),
            instance_id: instance_id.clone(),
            version: heads.first().map(|h| h.header.number),
            orphans: self.orphan_count(gid) as u32,
            crash: None,
            voice_unsupported: instance_id.as_deref().is_some_and(|i| self.pack_has_voice_chat(i)),
        };
        let decision = self.decision(gid);
        let holder_of = |k: &PeerKey| Some(self.lite(&st, k));
        if let Some(a) = self.active(gid) {
            card.state = HearthStateKind::Hosting;
            card.host = holder_of(&self.me);
            card.players = a.players();
        }
        if let Some(Play::Launching { steps, index }) = self.play_of(gid) {
            card.state = HearthStateKind::Launching;
            card.step = steps.get(usize::from(index)).map(|s| (*s).to_string());
            card.step_index = Some(index);
            card.step_count = steps.len() as u8;
            return Some(card);
        }
        if card.state == HearthStateKind::Hosting {
            return Some(card);
        }
        if let Some(p) = lock(&self.fetching).get(gid).copied() {
            card.state = HearthStateKind::Syncing;
            card.progress = Some(p);
        } else if heads.len() > 1 {
            card.state = HearthStateKind::Fork;
        } else if instance_id.is_none() {
            card.state = HearthStateKind::PackMissing;
        } else {
            match decision {
                Some(Decision::Join(h)) => {
                    card.state = HearthStateKind::Hosted;
                    card.host = holder_of(&h);
                    card.players = online.len() as u32;
                }
                Some(Decision::Unclean { holder, last_checkpoint }) => {
                    let head_no = heads.first().map_or(0, |h| h.header.number);
                    let at = last_checkpoint
                        .and_then(|id| self.version(gid, &id))
                        .filter(|v| v.header.number >= head_no)
                        .map(|v| v.header.created_at as i64);
                    card.state = HearthStateKind::Unclean;
                    card.unclean = Some(HearthUnclean { holder: self.lite(&st, &holder), checkpoint_at: at });
                }
                Some(Decision::Blocked) => card.state = HearthStateKind::Blocked,
                // Un membre a une version plus récente : la synchro de fond (`sync_heads`) la rapatrie, et l'état passe à
                // Syncing avec une vraie progression ; d'ici là, rien ne se télécharge.
                Some(Decision::Sync(_)) | Some(Decision::Host) | None => {}
            }
        }
        if let (HearthStateKind::PackMissing, Some(Decision::Join(h))) = (card.state, decision) {
            card.host = holder_of(&h);
        }
        if matches!(card.state, HearthStateKind::Idle | HearthStateKind::PackMissing) {
            card.crash = lock(&self.crashes).get(gid).map(|(k, hint)| HearthCrash {
                host: self.lite(&st, k),
                mine: *k == self.me,
                mod_hint: hint.clone(),
            });
        }
        Some(card)
    }

    /// Page du serveur. Le calcul de la place disque lit le dossier : à appeler hors du fil asynchrone principal.
    pub fn detail(&self, gid: &GroupId) -> Result<HearthDetail, String> {
        let st = self.require_state(gid)?;
        let card = self.card(gid).ok_or("ce groupe n'existe plus")?;
        let (graph, proposals) =
            self.with_group(gid, |g| (g.graph().clone(), g.proposals().cloned().collect::<Vec<_>>()))?;
        let heads = effective_heads(&graph, &st);
        let head = (heads.len() == 1).then(|| heads[0].clone());
        // La version la plus avancée qui existe (en-tête connu) et celle dont j'ai le monde en entier : un en-tête sans
        // contenu ne me met pas « à jour ».
        let newest = graph.latest_by_number(&st).map(|v| v.header.point());
        let my_latest =
            self.complete_heads_of(gid).iter().filter_map(|id| graph.get(id)).map(|v| v.header.point()).max();
        let now = now_secs();
        let meta = self.meta_of(gid);
        let unseen = |k: &PeerKey| -> Option<u32> {
            if *k == self.me || self.is_online(gid, k) {
                return None;
            }
            meta.seen.get(&key_hex(k)).map(|t| ((now - t).max(0) / 86_400) as u32)
        };
        let members: Vec<HearthMember> = st
            .members
            .iter()
            .map(|k| {
                let s = lock(&self.status).get(&(*gid, *k)).cloned().unwrap_or_default();
                let latest = if *k == self.me { my_latest } else { s.latest };
                let sync = match (latest, newest) {
                    (Some(l), Some(m)) if l >= m => "ok",
                    (Some(_), Some(_)) => "behind",
                    (None, Some(_)) if *k == self.me => "behind",
                    (None, None) if *k == self.me || s.online => "ok",
                    (Some(_), None) => "ok",
                    _ => "unknown",
                };
                HearthMember {
                    public_key: key_hex(k),
                    name: self.name_of(k),
                    online: *k == self.me || s.online,
                    is_me: *k == self.me,
                    is_creator: *k == st.creator,
                    sync: sync.to_string(),
                    version: latest.map(|p| p.number),
                    unseen_days: unseen(k),
                }
            })
            .collect();
        let versions = self.versions_view(&graph, &st, &heads, head.as_ref());
        let proposals = self.proposals_view(&st, &proposals);
        let blocker = head.as_ref().and_then(|h| {
            let a = h.header.author;
            let days = blocking_days(a == self.me, st.is_member(&a), unseen(&a), self.world_complete(h))?;
            Some(HearthBlocker { member: self.lite(&st, &a), days })
        });
        let fork = self.fork_view(&heads);
        let settings = HearthSettings {
            keep_background: meta.keep_background,
            disk_bytes: self.group_disk_bytes(gid),
            outbox_pending: self.outbox.pending().iter().filter(|e| e.group_id() == *gid).count() as u32,
            outbox_failed: self.outbox_failed_text(gid),
            instance_name: self.instance_of(gid).and_then(|i| self.instances.get(&i).ok()).map(|i| i.name),
        };
        Ok(HearthDetail {
            card,
            members,
            versions,
            proposals,
            blocker,
            fork,
            orphans: self.orphans_view(gid),
            settings,
        })
    }

    /// Les versions du graphe, de la plus récente à la plus ancienne.
    fn versions_view(
        &self,
        graph: &VersionGraph,
        st: &GroupState,
        heads: &[SignedVersion],
        head: Option<&SignedVersion>,
    ) -> Vec<HearthVersion> {
        let mainline: HashSet<VersionId> =
            head.map(|h| graph.ancestry(&h.id()).into_iter().collect()).unwrap_or_default();
        let head_ids: HashSet<VersionId> = heads.iter().map(SignedVersion::id).collect();
        let complete = lock(&self.complete).clone();
        let mut versions: Vec<HearthVersion> = graph
            .iter()
            .map(|(id, v)| HearthVersion {
                id: id.to_hex(),
                number: v.header.number,
                kind: match v.header.kind {
                    VersionKind::Session => "session",
                    VersionKind::Checkpoint => "checkpoint",
                    VersionKind::Restore { .. } => "restore",
                }
                .to_string(),
                author: key_hex(&v.header.author),
                author_name: self.name_of(&v.header.author),
                created_at: v.header.created_at as i64,
                played_secs: v.header.played_secs,
                total_size: v.header.total_size,
                is_head: head_ids.contains(id),
                side_branch: v.header.epoch < st.epoch && head.is_some() && !mainline.contains(id),
                available: complete.contains(&v.header.collection),
            })
            .collect();
        versions.sort_by(|a, b| b.number.cmp(&a.number).then(a.id.cmp(&b.id)));
        versions
    }

    /// Les propositions en cours, avec le décompte des votes.
    fn proposals_view(&self, st: &GroupState, proposals: &[Proposal]) -> Vec<HearthProposal> {
        proposals
            .iter()
            .map(|p| {
                let (approvals, needed) = p.approvals(st);
                let i_voted = p.sigs.iter().any(|(k, _)| *k == self.me);
                let (kind, subject) = match &p.op {
                    GroupOp::ContinueWithout { absent, .. } => ("continue_without", Some(*absent)),
                    GroupOp::AddMember { key } => ("add_member", Some(*key)),
                    GroupOp::RemoveMember { key } => ("remove_member", Some(*key)),
                    GroupOp::PackUpdate { .. } => ("pack_update", None),
                    GroupOp::Leave => ("leave", None),
                    GroupOp::SetGovernance { .. } => ("set_governance", None),
                    GroupOp::Create { .. } => ("create", None),
                };
                let excluded = matches!(&p.op, GroupOp::ContinueWithout { absent, .. } if *absent == self.me);
                HearthProposal {
                    id: hex::encode(p.id()),
                    kind: kind.to_string(),
                    subject: subject.map(|k| self.lite(st, &k)),
                    approvals: approvals as u32,
                    needed: needed as u32,
                    i_voted,
                    can_vote: !i_voted && !excluded && st.is_member(&self.me),
                }
            })
            .collect()
    }

    /// Les têtes concurrentes d'une fourche (vide quand la lignée est unique).
    fn fork_view(&self, heads: &[SignedVersion]) -> Vec<HearthBranch> {
        if heads.len() > 1 {
            heads
                .iter()
                .map(|v| HearthBranch {
                    version_id: v.id().to_hex(),
                    number: v.header.number,
                    author_name: self.name_of(&v.header.author),
                    created_at: v.header.created_at as i64,
                    played_secs: v.header.played_secs,
                    total_size: v.header.total_size,
                })
                .collect()
        } else {
            Vec::new()
        }
    }

    /// Phrase affichable sur la version de ce groupe que les amis ont refusée pour de bon (file d'envoi, état `failed`).
    pub(super) fn outbox_failed_text(&self, gid: &GroupId) -> Option<String> {
        let e = self.outbox.pending().into_iter().rfind(|e| e.group_id() == *gid && e.failed.is_some())?;
        let size = human_size(e.version.header.total_size);
        Some(match e.failed.as_deref() {
            Some("oversize") => format!(
                "Ta dernière partie ({size}) n'a pas été envoyée : elle est beaucoup plus grosse que la précédente et tes amis ne la prennent pas toute seule. Elle sera récupérée chez toi quand un ami clique sur Jouer ; garde Cubelink ouvert d'ici là."
            ),
            _ => format!("Ta dernière partie ({size}) n'a pas pu être envoyée : tes amis l'ont refusée."),
        })
    }
}
