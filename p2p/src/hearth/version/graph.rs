//! Insertion dans le graphe des versions : règles, quotas et éviction.

use std::collections::BTreeSet;

use super::{
    Inserted, SignedVersion, VersionError, VersionGraph, VersionHeader, VersionId, VersionKind, MAX_VERSIONS,
    MAX_VERSIONS_PER_AUTHOR, MAX_VERSIONS_PER_HOUR,
};
use crate::hearth::model::GroupState;
use crate::presence::PeerKey;

impl VersionGraph {
    /// Admet (ou non) les versions dont le parent est absent. Réservé au rechargement du disque : les quotas
    /// évincent des ancêtres encore référencés, leurs enfants restent des bases valables.
    pub fn set_lenient_parents(&mut self, on: bool) {
        self.lenient_parents = on;
    }

    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.versions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.versions.is_empty()
    }

    pub fn contains(&self, id: &VersionId) -> bool {
        self.versions.contains_key(id)
    }

    pub fn get(&self, id: &VersionId) -> Option<&SignedVersion> {
        self.versions.get(id)
    }

    /// Toutes les versions, par identifiant croissant.
    pub fn iter(&self) -> impl Iterator<Item = (&VersionId, &SignedVersion)> {
        self.versions.iter()
    }

    /// Enfants connus d'une version (identifiants croissants).
    pub fn children_of(&self, id: &VersionId) -> Vec<VersionId> {
        self.children.get(id).map(|c| c.iter().copied().collect()).unwrap_or_default()
    }

    pub(super) fn has_children(&self, id: &VersionId) -> bool {
        self.children.get(id).is_some_and(|c| !c.is_empty())
    }

    /// Insère une version après l'avoir validée contre l'état du groupe (voir les règles en tête de module).
    pub fn insert(&mut self, state: &GroupState, version: SignedVersion) -> Result<Inserted, VersionError> {
        let h = &version.header;
        h.validate()?;
        if h.group_id != state.id {
            return Err(VersionError::WrongGroup);
        }
        let id = h.id();
        if self.versions.contains_key(&id) {
            return Ok(Inserted::AlreadyKnown);
        }
        if !state.is_member(&h.author) {
            return Err(VersionError::NotMember);
        }
        if h.epoch > state.epoch {
            return Err(VersionError::FutureEpoch { version: h.epoch, current: state.epoch });
        }
        if !version.verify() {
            return Err(VersionError::BadSignature);
        }
        self.check_lineage(state, h)?;
        if let VersionKind::Restore { from } = h.kind {
            if let Some(src) = self.versions.get(&from) {
                if src.header.collection != h.collection || src.header.total_size != h.total_size {
                    return Err(VersionError::RestoreMismatch);
                }
            }
        }
        // Quotas par auteur : on évince les plus anciennes versions non protégées de l'auteur plutôt que de refuser.
        let author = h.author;
        let (total, in_window) = self.author_counts(&author, h.created_at);
        let mut over = (total + 1).saturating_sub(MAX_VERSIONS_PER_AUTHOR);
        if in_window >= MAX_VERSIONS_PER_HOUR {
            over = over.max(1);
        }
        if over > 0 && self.evict_oldest_unprotected(&author, over) < over {
            return Err(VersionError::TooManyVersions);
        }
        if self.versions.len() >= MAX_VERSIONS {
            return Err(VersionError::TooManyVersions);
        }

        let parent = h.parent;
        let header = h.clone();
        self.versions.insert(id, version);
        if let Some(p) = parent {
            self.children.entry(p).or_default().insert(id);
        }
        self.prune_inconsistent_children(&id, &header);
        Ok(Inserted::New)
    }

    /// `(versions de l'auteur, versions de l'auteur datées dans l'heure autour de `at`)`.
    fn author_counts(&self, author: &PeerKey, at: u64) -> (usize, usize) {
        let mut total = 0;
        let mut window = 0;
        for v in self.versions.values().filter(|v| v.header.author == *author) {
            total += 1;
            if v.header.created_at.abs_diff(at) < 3600 {
                window += 1;
            }
        }
        (total, window)
    }

    /// Versions protégées de l'éviction : toute pointe (version sans enfant) et ses ancêtres jusqu'au dernier point
    /// de reprise inclus (ou la racine).
    fn protected_set(&self) -> BTreeSet<VersionId> {
        let mut keep = BTreeSet::new();
        for (id, _) in self.versions.iter().filter(|(id, _)| !self.has_children(id)) {
            let mut cur = Some(*id);
            while let Some(c) = cur {
                let Some(v) = self.versions.get(&c) else { break };
                if !keep.insert(c) {
                    break;
                }
                if v.header.kind == VersionKind::Checkpoint {
                    break;
                }
                cur = v.header.parent;
            }
        }
        keep
    }

    /// Retire jusqu'à `n` versions de `author`, les plus anciennes d'abord (époque, numéro), hors versions
    /// protégées. Renvoie le nombre retiré. Les enfants d'une version retirée gardent leur parent (désormais inconnu).
    fn evict_oldest_unprotected(&mut self, author: &PeerKey, n: usize) -> usize {
        let keep = self.protected_set();
        let mut cands: Vec<(u64, u64, VersionId)> = self
            .versions
            .iter()
            .filter(|(id, v)| v.header.author == *author && !keep.contains(id))
            .map(|(id, v)| (v.header.epoch, v.header.number, *id))
            .collect();
        cands.sort();
        let mut done = 0;
        for (_, _, id) in cands.into_iter().take(n) {
            if let Some(v) = self.versions.remove(&id) {
                if let Some(set) = v.header.parent.and_then(|p| self.children.get_mut(&p)) {
                    set.remove(&id);
                }
                self.children.remove(&id);
                self.evicted.push(id);
                done += 1;
            }
        }
        done
    }

    /// Versions évincées par les quotas depuis le dernier appel.
    pub fn take_evicted(&mut self) -> Vec<VersionId> {
        std::mem::take(&mut self.evicted)
    }

    fn check_lineage(&self, state: &GroupState, h: &VersionHeader) -> Result<(), VersionError> {
        let Some(pid) = h.parent else {
            // `validate` impose déjà numéro 1 et époque 0 sans parent.
            return Ok(());
        };
        match self.versions.get(&pid) {
            Some(p) => {
                let p = &p.header;
                if h.number != p.number + 1 {
                    return Err(VersionError::BadNumber { expected: p.number + 1, got: h.number });
                }
                let same_epoch = h.epoch == p.epoch;
                let epoch_start = h.epoch > p.epoch && state.base_for_epoch(h.epoch) == Some(pid);
                if same_epoch || epoch_start {
                    Ok(())
                } else {
                    Err(VersionError::BadEpoch)
                }
            }
            None if self.lenient_parents => Ok(()),
            None if h.epoch > 0 && state.base_for_epoch(h.epoch) == Some(pid) => Ok(()),
            None => Err(VersionError::ParentUnknown(pid)),
        }
    }

    /// Une base arrivée après ses enfants : retire ceux qui ne collent pas (et leurs descendants).
    fn prune_inconsistent_children(&mut self, id: &VersionId, parent: &VersionHeader) {
        let bad: Vec<VersionId> = self
            .children_of(id)
            .into_iter()
            .filter(|c| {
                self.versions
                    .get(c)
                    .is_some_and(|c| c.header.number != parent.number + 1 || c.header.epoch < parent.epoch)
            })
            .collect();
        for c in bad {
            tracing::warn!(version = %c, "version écartée : incohérente avec son parent arrivé après elle");
            self.remove_subtree(&c);
        }
    }

    fn remove_subtree(&mut self, root: &VersionId) {
        let mut stack = vec![*root];
        while let Some(id) = stack.pop() {
            stack.extend(self.children_of(&id));
            self.children.remove(&id);
            if let Some(v) = self.versions.remove(&id) {
                if let Some(p) = v.header.parent {
                    if let Some(set) = self.children.get_mut(&p) {
                        set.remove(&id);
                    }
                }
            }
        }
    }
}
