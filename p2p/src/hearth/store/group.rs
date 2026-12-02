//! Accès au groupe : état, chaîne d'opérations, dossiers, ajout d'opérations.

use std::path::{Path, PathBuf};

use super::{io_err, json_line, write_atomic, Group, GroupKey, StoreError};
use crate::hearth::model::{GroupId, GroupState, ModelError, SignedOp, MAX_OPS};
use crate::hearth::version::{SignedVersion, VersionGraph, VersionId};

impl Group {
    pub fn id(&self) -> GroupId {
        self.state.id
    }

    pub fn state(&self) -> &GroupState {
        &self.state
    }

    /// Chaîne d'opérations complète.
    pub fn ops(&self) -> &[SignedOp] {
        &self.ops
    }

    /// Au plus `limit` opérations de numéro supérieur à `after`.
    pub fn ops_after(&self, after: u64, limit: usize) -> Vec<SignedOp> {
        // Les opérations sont numérotées 1, 2, … sans trou : l'opération `n` est à l'indice `n - 1`.
        let start = usize::try_from(after).unwrap_or(usize::MAX).min(self.ops.len());
        self.ops[start..].iter().take(limit).cloned().collect()
    }

    pub fn graph(&self) -> &VersionGraph {
        &self.graph
    }

    /// Têtes actuelles du groupe (identifiants).
    pub fn heads(&self) -> Vec<VersionId> {
        self.graph.heads(&self.state).iter().map(|v| v.id()).collect()
    }

    /// Au plus `limit` versions de numéro supérieur à `after_number`, par numéro croissant.
    pub fn versions_after(&self, after_number: u64, limit: usize) -> Vec<SignedVersion> {
        let mut v: Vec<&SignedVersion> =
            self.graph.iter().map(|(_, v)| v).filter(|v| v.header.number > after_number).collect();
        v.sort_by_key(|v| (v.header.number, v.id()));
        v.into_iter().take(limit).cloned().collect()
    }

    pub fn key(&self) -> &GroupKey {
        &self.key
    }

    /// Fichiers ou versions écartés à la relecture (raison affichable), pour le diagnostic.
    pub fn skipped(&self) -> &[String] {
        &self.skipped
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Monde matérialisé de la tête (`world/`).
    pub fn world_dir(&self) -> PathBuf {
        self.dir.join("world")
    }

    /// File d'envoi persistante (`outbox/`).
    pub fn outbox_dir(&self) -> PathBuf {
        self.dir.join("outbox")
    }

    /// Serveur dédié installé pour ce groupe (`server/`).
    pub fn server_dir(&self) -> PathBuf {
        self.dir.join("server")
    }

    /// Remplace la clé de groupe (renouvelée après un `RemoveMember`).
    pub fn set_key(&mut self, key: GroupKey) -> Result<(), StoreError> {
        write_atomic(&self.dir.join("group.key"), key.as_bytes(), true).map_err(io_err("écriture de group.key"))?;
        self.key = key;
        Ok(())
    }

    // --- opérations ---------------------------------------------------------------------------------

    /// Applique les opérations de `ops` qui prolongent notre chaîne (celles déjà connues doivent être
    /// identiques, sinon [`StoreError::Diverged`]). Tout ou rien. Rend le nombre d'opérations ajoutées.
    pub fn append_ops(&mut self, ops: &[SignedOp]) -> Result<usize, StoreError> {
        let mut state = self.state.clone();
        let mut ever = self.ever.clone();
        let mut fresh: Vec<&SignedOp> = Vec::new();
        for op in ops {
            if op.op_seq <= state.op_seq {
                let mine = usize::try_from(op.op_seq).ok().and_then(|n| n.checked_sub(1)).and_then(|i| self.ops.get(i));
                if mine.map(SignedOp::hash) != Some(op.hash()) {
                    return Err(StoreError::Diverged);
                }
                continue;
            }
            if self.ops.len() + fresh.len() >= MAX_OPS {
                return Err(StoreError::Model(ModelError::TooManyOps));
            }
            state.apply(op)?;
            ever.extend(state.members.iter().copied());
            fresh.push(op);
        }
        if fresh.is_empty() {
            return Ok(0);
        }
        let mut all = self.ops.clone();
        all.extend(fresh.iter().map(|o| (*o).clone()));
        let mut data = Vec::new();
        for op in &all {
            data.extend(json_line(op));
        }
        write_atomic(&self.dir.join("ops.jsonl"), &data, false).map_err(io_err("écriture de ops.jsonl"))?;
        let added = fresh.len();
        self.ops = all;
        self.state = state;
        self.ever = ever;
        self.purge_stale_proposals();
        Ok(added)
    }

    /// Ajoute une opération (cas courant de [`Self::append_ops`]).
    pub fn append_op(&mut self, op: &SignedOp) -> Result<(), StoreError> {
        if op.op_seq != self.state.next_op_seq() {
            return Err(ModelError::BadSeq { expected: self.state.next_op_seq(), got: op.op_seq }.into());
        }
        self.append_ops(std::slice::from_ref(op)).map(|_| ())
    }
}
