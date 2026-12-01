//! Ce que le serveur demande à l'application : le délégué du protocole.

use crate::hearth::lease::{Claim, ClaimReply, Lease, LeaseId, ReleaseReason};
use crate::hearth::model::{GroupId, GroupState, OpHash, Proposal, Sig, SignedOp};
use crate::hearth::store::GroupKey;
use crate::hearth::version::{SignedVersion, VersionId};
use crate::presence::PeerKey;

/// Logique de l'application derrière le protocole. Toutes les méthodes sont **synchrones et rapides** (elles
/// lisent ou modifient des structures en mémoire ; un travail long se lance avec `tokio::spawn`). Le protocole a
/// déjà vérifié l'identité et l'appartenance de l'émetteur et la forme de la demande ; le délégué garde la
/// décision métier.
pub trait HearthDelegate: Send + Sync + 'static {
    /// `key` est-elle un ami accepté ?
    fn is_friend(&self, key: &PeerKey) -> bool;
    /// État courant du groupe, s'il est connu de ce nœud.
    fn group_state(&self, group: &GroupId) -> Option<GroupState>;
    /// Au plus `limit` opérations de numéro supérieur à `after`.
    fn ops_after(&self, group: &GroupId, after: u64, limit: usize) -> Vec<SignedOp>;
    /// Au plus `limit` versions de numéro supérieur à `after_number` (numéro croissant).
    fn versions_after(&self, group: &GroupId, after_number: u64, limit: usize) -> Vec<SignedVersion>;
    /// Têtes du groupe.
    fn heads(&self, group: &GroupId) -> Vec<VersionId>;
    /// Versions que ce nœud peut servir en entier : chaque tête dont le contenu est là, ou à défaut son plus proche
    /// ancêtre complet. Par défaut, les têtes.
    fn complete_heads(&self, group: &GroupId) -> Vec<VersionId> {
        self.heads(group)
    }
    /// Notre propre bail signé (partie hébergée ou en préparation), tel qu'annoncé : il est signé, donc inchangé. Le
    /// bail d'un tiers n'est pas relayé (le récepteur ne croit que le bail annoncé par son titulaire).
    fn lease(&self, group: &GroupId) -> Option<Lease>;
    /// Ce nœud a-t-il l'en-tête de cette version **et** tout son contenu ?
    fn have_version(&self, group: &GroupId, version: &VersionId) -> bool;
    /// Cette version offerte, ce membre l'a **refusée** et ne la tirera pas tout seul (par exemple parce qu'elle
    /// dépasse le seuil de croissance) ? Rend un code court (`oversize`) : l'émetteur cesse alors de l'attendre.
    fn refused_version(&self, _group: &GroupId, _version: &VersionId) -> Option<String> {
        None
    }

    /// Un membre a répondu à notre sonde ou nous a sondés (état annoncé). Sans effet par défaut.
    /// `heads` : têtes du graphe de l'émetteur ; `complete_heads` : ses versions complètes (`None` : nœud ancien).
    fn on_status(
        &self,
        _from: PeerKey,
        _group: &GroupId,
        _op_seq: u64,
        _heads: &[VersionId],
        _complete_heads: Option<&[VersionId]>,
    ) {
    }
    /// Bail annoncé par son titulaire (déjà contrôlé : groupe, titulaire = émetteur, membre, durée).
    fn on_lease(&self, from: PeerKey, lease: Lease);
    /// Un membre veut prendre le bail (première phase) : le témoin répond `Ack` ou `Conflict` (voir
    /// `LeaseTable::claim`). Le claim est déjà contrôlé : groupe, émetteur = titulaire, membre, époque courante.
    fn on_claim(&self, from: PeerKey, claim: Claim) -> Result<ClaimReply, String>;
    /// Fin de partie du titulaire (`lease_id`, dernier `seq`, raison), avec la version publiée s'il y en a une.
    fn on_lease_release(
        &self,
        from: PeerKey,
        group: &GroupId,
        lease_id: LeaseId,
        last_seq: u64,
        reason: ReleaseReason,
        version: Option<VersionId>,
    );
    /// Invitation (chaîne complète rejouée, nous et l'invitant en sommes membres). À l'application d'en faire
    /// une carte à accepter, ou de refuser ; elle ne stocke la clé qu'avec l'accord de l'utilisateur.
    fn on_invite(&self, from: PeerKey, ops: Vec<SignedOp>, key: GroupKey) -> Result<(), String>;
    /// Proposition reçue (déjà validée contre l'état du groupe).
    fn on_proposal(&self, from: PeerKey, group: &GroupId, proposal: Proposal) -> Result<(), String>;
    /// Vote de `from` (sa signature n'est pas encore vérifiée : `Group::add_vote` la contrôle).
    fn on_vote(&self, from: PeerKey, group: &GroupId, proposal_id: OpHash, sig: Sig) -> Result<(), String>;
    /// Une version existe (signature et appartenance de l'auteur vérifiées). À l'application d'ingérer
    /// l'en-tête (en rattrapant au besoin les versions parentes auprès de `from`) et de rapatrier les blobs.
    fn on_version_offer(&self, from: PeerKey, version: SignedVersion) -> Result<(), String>;
}
