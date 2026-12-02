//! Têtes et versions du monde : publication, restauration, ramasse-miettes.

use super::*;

impl HearthRuntime {
    /// Têtes de la lignée (un monde par tête distincte).
    pub fn heads_of(&self, gid: &GroupId) -> Option<Vec<SignedVersion>> {
        self.with_group(gid, |g| effective_heads(g.graph(), g.state())).ok()
    }

    /// La version actuelle : la tête unique. `None` : aucune version, ou fourche.
    pub fn head(&self, gid: &GroupId) -> Option<SignedVersion> {
        let mut h = self.heads_of(gid)?;
        (h.len() == 1).then(|| h.remove(0))
    }

    /// La version la plus avancée dont le monde est en entier sur ce PC : la tête unique si son contenu est là, sinon
    /// son plus proche ancêtre (même période) qui l'est. C'est d'elle que repart un `ContinueWithout` : repartir d'une
    /// tête dont personne n'a le contenu ne débloquerait rien. `None` : fourche, aucune version, ou aucun contenu.
    pub fn complete_head(&self, gid: &GroupId) -> Option<SignedVersion> {
        let head = self.head(gid)?;
        let epoch = self.state(gid)?.epoch;
        self.with_group(gid, |g| self.nearest_complete(g.graph(), &head.id(), epoch).cloned()).ok().flatten()
    }

    /// `id` si son monde est en entier sur ce PC, sinon son plus proche ancêtre qui l'est, sans quitter l'époque `epoch`.
    pub(super) fn nearest_complete<'g>(
        &self,
        graph: &'g VersionGraph,
        id: &VersionId,
        epoch: u64,
    ) -> Option<&'g SignedVersion> {
        graph
            .ancestry(id)
            .iter()
            .filter_map(|a| graph.get(a))
            // La tête elle-même passe toujours : après un `ContinueWithout` elle est la base, d'une époque précédente.
            .enumerate()
            .take_while(|(i, v)| *i == 0 || v.header.epoch == epoch)
            .map(|(_, v)| v)
            .find(|v| self.world_complete(v))
    }

    /// Ce que ce PC annonce comme « ma version » : pour chaque tête du graphe, elle-même si son monde est en entier ici,
    /// sinon son plus proche ancêtre complet. Une tête dont on n'a que l'en-tête n'est jamais annoncée (personne ne
    /// pourrait y jouer en s'y fiant) ; les en-têtes, eux, continuent de circuler par `heads`.
    pub fn complete_heads_of(&self, gid: &GroupId) -> Vec<VersionId> {
        let Some(epoch) = self.state(gid).map(|s| s.epoch) else { return Vec::new() };
        self.with_group(gid, |g| {
            let mut out: Vec<VersionId> = Vec::new();
            for h in g.graph().heads(g.state()) {
                if let Some(v) = self.nearest_complete(g.graph(), &h.id(), epoch) {
                    if !out.contains(&v.id()) {
                        out.push(v.id());
                    }
                }
            }
            out
        })
        .unwrap_or_default()
    }

    /// L'erreur « personne n'a le contenu de la tête » (voir [`HEAD_UNAVAILABLE`]), avec le repli possible : la dernière
    /// version complète ici. Le nom de l'auteur ne contient jamais le séparateur.
    pub fn head_unavailable_error(&self, gid: &GroupId, head: &SignedVersion) -> String {
        let prev = self.complete_head(gid).map(|v| v.header.number.to_string()).unwrap_or_default();
        let name = self.name_of(&head.header.author).replace('|', " ");
        format!("{HEAD_UNAVAILABLE}|{}|{prev}|{name}", head.header.number)
    }

    /// Une erreur de `fetch_version` qui veut dire « personne ne peut fournir ce monde » (et non : disque plein, version
    /// trop grosse à confirmer, mise à jour déjà en cours). Une erreur de transfert (`transfert impossible`) n'en fait pas
    /// partie : une coupure réseau se réessaie, voir [`Self::is_unserved_after_probe`].
    pub(super) fn is_unserved(e: &str) -> bool {
        e == NO_MEMBER_ONLINE || e.starts_with("aucun membre joignable")
    }

    /// Une erreur de transfert est aussi « personne ne peut fournir ce monde » quand une sonde `Have` ne trouve plus aucun
    /// membre qui l'ait (le pair contacté n'a que l'en-tête). Si l'un l'a, c'est un accroc réseau : l'erreur reste affichée.
    pub(super) async fn is_unserved_after_probe(self: &Arc<Self>, gid: &GroupId, v: &SignedVersion, e: &str) -> bool {
        Self::is_unserved(e) || (e.starts_with("transfert impossible") && !self.online_member_has_world(gid, v).await)
    }

    pub fn is_fork(&self, gid: &GroupId) -> bool {
        self.heads_of(gid).is_some_and(|h| h.len() > 1)
    }

    pub fn version(&self, gid: &GroupId, id: &VersionId) -> Option<SignedVersion> {
        self.with_group(gid, |g| g.graph().get(id).cloned()).ok().flatten()
    }

    /// Publie le contenu de `dir` comme nouvelle version du groupe.
    pub async fn publish_version(
        self: &Arc<Self>,
        gid: GroupId,
        dir: &Path,
        kind: VersionKind,
        parent: Option<(VersionId, u64)>,
        played_secs: u64,
    ) -> Result<SignedVersion, String> {
        let pw: PublishedWorld = self.world()?.publish_dir(&gid, dir).await.map_err(|e| e.to_string())?;
        self.record_version(gid, kind, parent, played_secs, pw.collection, pw.total_size)
    }

    /// Signe et enregistre une version dont le contenu est déjà dans le magasin, puis la met en file d'envoi.
    pub fn record_version(
        &self,
        gid: GroupId,
        kind: VersionKind,
        parent: Option<(VersionId, u64)>,
        played_secs: u64,
        collection: [u8; 32],
        total_size: u64,
    ) -> Result<SignedVersion, String> {
        let state = self.require_state(&gid)?;
        let header = VersionHeader {
            group_id: gid,
            number: parent.map_or(1, |p| p.1 + 1),
            parent: parent.map(|p| p.0),
            epoch: if parent.is_some() { state.epoch } else { 0 },
            author: self.me,
            pack_hash: state.pack.manifest_hash.clone(),
            created_at: now_secs().max(0) as u64,
            played_secs,
            kind,
            collection,
            total_size,
        };
        let v = SignedVersion::sign(&*self.identity, header).map_err(|e| e.to_string())?;
        self.with_group(&gid, |g| g.add_version(v.clone()).map(|_| ()).map_err(|e| e.to_string()))??;
        lock(&self.complete).insert(collection);
        self.outbox.enqueue(v.clone()).map_err(|e| e.to_string())?;
        self.outbox.wake();
        self.emit_state();
        Ok(v)
    }

    /// Restaure `from` : une nouvelle version, enfant de la tête, qui reprend son contenu. Rien n'est supprimé.
    pub async fn restore(self: &Arc<Self>, gid: GroupId, from: VersionId) -> Result<SignedVersion, String> {
        if self.active(&gid).is_some() {
            return Err("arrête le serveur avant de restaurer une version".into());
        }
        let src = self.version(&gid, &from).ok_or("version introuvable")?;
        let head = self.head(&gid).ok_or("deux versions existent : choisis d'abord laquelle garder")?;
        if head.id() == from || head.header.collection == src.header.collection {
            return Err("c'est déjà la version actuelle".into());
        }
        // La version n'est plus sur ce PC (libérée par le ramasse-miettes) : on la rapatrie chez un membre en ligne, et sinon
        // on le dit en clair plutôt que de montrer l'erreur de transfert.
        let hold = GcHold::new(self, src.header.collection);
        if let Err(e) = self.fetch_version_user(gid, &src, None).await {
            return Err(if e == NO_MEMBER_ONLINE && !self.world_complete(&src) {
                "le contenu de cette version n'est plus sur ce PC et aucun membre ne l'a en ligne".into()
            } else {
                e
            });
        }
        let out = self.record_version(
            gid,
            VersionKind::Restore { from },
            Some((head.id(), head.header.number)),
            0,
            src.header.collection,
            src.header.total_size,
        );
        drop(hold);
        out
    }

    /// Fourche : garde la version `keep`. Chaque autre tête reçoit une version `Restore` de `keep`.
    pub async fn resolve_fork(self: &Arc<Self>, gid: GroupId, keep: VersionId) -> Result<(), String> {
        let kept = self.version(&gid, &keep).ok_or("version introuvable")?;
        // Les têtes encore en jeu : celles qu'une résolution précédente a absorbées ne reçoivent pas de nouvelle `Restore`.
        let open: Vec<SignedVersion> =
            self.with_group(&gid, |g| g.graph().open_heads(g.state()).into_iter().cloned().collect())?;
        if !open.iter().any(|h| h.header.collection == kept.header.collection) {
            return Err("cette version n'est pas l'une des deux en jeu".into());
        }
        let _hold = GcHold::new(self, kept.header.collection);
        self.fetch_version_user(gid, &kept, None).await?;
        for h in open.into_iter().filter(|h| h.header.collection != kept.header.collection) {
            self.record_version(
                gid,
                VersionKind::Restore { from: keep },
                Some((h.id(), h.header.number)),
                0,
                kept.header.collection,
                kept.header.total_size,
            )?;
        }
        Ok(())
    }

    /// Libère les mondes des vieilles versions (gardées : têtes, parent, partie matérialisée, file d'envoi, moins de
    /// 14 jours depuis la réception ici). Chez tous les membres, pas seulement l'hôte. Les en-têtes restent : l'historique
    /// garde la ligne, sans le bouton « Restaurer » (voir `HearthVersion.available`).
    pub async fn gc_versions(&self, gid: GroupId) {
        self.gc_versions_at(gid, now_secs().max(0) as u64).await;
    }

    /// [`HearthRuntime::gc_versions`] avec l'heure donnée (tests).
    pub async fn gc_versions_at(&self, gid: GroupId, now: u64) {
        let Ok(world) = self.world() else { return };
        // Un rapatriement du groupe est en cours : ce qu'il vient de télécharger ne doit pas disparaître sous ses pieds.
        if lock(&self.fetching).contains_key(&gid) {
            return;
        }
        let mut keep: HashSet<[u8; 32]> = self.outbox.pinned_collections().into_iter().map(|(_, c)| c).collect();
        keep.extend(lock(&self.gc_hold).keys().copied());
        let all: Vec<SignedVersion> =
            self.with_group(&gid, |g| g.graph().iter().map(|(_, v)| v.clone()).collect()).unwrap_or_default();
        let mut keep_ids: HashSet<VersionId> = HashSet::new();
        for h in self.heads_of(&gid).unwrap_or_default() {
            keep_ids.insert(h.id());
            keep_ids.extend(h.header.parent);
        }
        keep_ids.extend(self.materialized(&gid));
        for v in &all {
            // L'âge court depuis l'arrivée sur ce PC, pas depuis `created_at` que l'auteur déclare lui-même.
            let received = self.with_group(&gid, |g| g.received_at(&v.id())).ok().flatten().unwrap_or(now);
            if keep_ids.contains(&v.id()) || received.saturating_add(KEEP_VERSIONS_SECS) > now {
                keep.insert(v.header.collection);
            }
        }
        let mut released = HashSet::new();
        for v in &all {
            let c = v.header.collection;
            if !keep.contains(&c) && released.insert(c) && lock(&self.complete).remove(&c) {
                let _ = world.release(&gid, &c).await;
            }
        }
        // La mesure recharge toutes les collections du groupe : refaite après une libération, ou si elle date de plus d'une
        // minute (ce passage a lieu à chaque synchro). Un rapatriement remesure de son côté.
        let stale = lock(&self.group_bytes_at).get(&gid).is_none_or(|t| t.elapsed() >= GROUP_BYTES_EVERY);
        if !released.is_empty() || stale {
            self.refresh_group_bytes(gid).await;
        }
        if !released.is_empty() {
            self.emit_state();
        }
    }

    /// Mesure les blobs du groupe dans le magasin et garde le résultat pour la page du serveur.
    pub async fn refresh_group_bytes(&self, gid: GroupId) {
        let Ok(world) = self.world() else { return };
        let bytes = world.group_bytes(&gid).await;
        lock(&self.group_bytes).insert(gid, bytes);
        lock(&self.group_bytes_at).insert(gid, Instant::now());
    }

    /// Place prise par le groupe : ses blobs (mesurés en tâche de fond) plus ses petits fichiers (en-têtes, opérations,
    /// file d'envoi). Avant la première mesure, repli sur la taille signée des mondes complets, sans doublon de
    /// collection : jamais « 300 Mo » quand le magasin en pèse bien plus.
    pub(super) fn group_disk_bytes(&self, gid: &GroupId) -> u64 {
        let files = dir_size(&self.store.group_dir(gid));
        if let Some(b) = lock(&self.group_bytes).get(gid) {
            return files + b;
        }
        let complete = lock(&self.complete).clone();
        let mut seen: HashSet<[u8; 32]> = HashSet::new();
        let estimate: u64 = self
            .with_group(gid, |g| {
                g.graph()
                    .iter()
                    .filter(|(_, v)| complete.contains(&v.header.collection) && seen.insert(v.header.collection))
                    .map(|(_, v)| v.header.total_size)
                    .sum()
            })
            .unwrap_or(0);
        files + estimate
    }
}

/// Taille d'un dossier, bornée (un dossier immense ne fige pas l'écran).
pub(super) fn dir_size(root: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![root.to_path_buf()];
    let mut seen = 0usize;
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > 300_000 {
                return total;
            }
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                stack.push(e.path());
            } else if t.is_file() {
                total += e.metadata().map_or(0, |m| m.len());
            }
        }
    }
    total
}
