//! Politiques d'accès de l'hôte : autorisation des transferts et des demandes à rejoindre.

use std::sync::Arc;

use p2p_lib::join_request::JoinPolicy;
use p2p_lib::presence::PeerKey;
use p2p_lib::reach::Reach;

use super::fetcher::ShareState;
use crate::authz::FriendsAuthz;

/// Autorisation du manifeste côté hôte : comme `FriendsAuthz`, mais avec la RAISON du refus
/// (pas ami, partage de mods désactivé, ou rien de partagé), annoncée à l'invité.
pub(super) struct HostAuthz {
    pub(super) authz: Arc<FriendsAuthz>,
    pub(super) share_mods: Arc<dyn Fn() -> bool + Send + Sync>,
    pub(super) share: Arc<ShareState>,
}

impl p2p_lib::transfer::send::PeerAuthorizer for HostAuthz {
    fn is_allowed(&self, public_key: &str) -> bool {
        p2p_lib::transfer::send::PeerAuthorizer::is_allowed(self.authz.as_ref(), public_key)
    }
    fn admitted(&self, public_key: &str) {
        p2p_lib::transfer::send::PeerAuthorizer::admitted(self.authz.as_ref(), public_key)
    }
    fn denial(&self, public_key: &str) -> Reach {
        let key = public_key.to_lowercase();
        let join =
            hex::decode(&key).ok().and_then(|b| <[u8; 32]>::try_from(b).ok()).map(|k| self.authz.join_denial(&k));
        if join.is_none() || join == Some(Reach::NotFriend) {
            Reach::NotFriend
        } else if !(self.share_mods)() {
            Reach::SharingOff
        } else if self.share.current().is_none() {
            Reach::NothingShared
        } else {
            // Ami (ou membre du groupe), mais pas invité pour cette partie : il peut demander à rejoindre.
            Reach::NotInvited
        }
    }
}

/// Règle de jonction vue par le protocole de demande : une partie est partagée tant que l'hôte sert un manifeste ;
/// l'accès accordé va dans `SessionAccess`.
pub(super) struct HostJoinPolicy {
    pub(super) share: Arc<ShareState>,
    pub(super) authz: Arc<FriendsAuthz>,
}

impl JoinPolicy for HostJoinPolicy {
    fn is_sharing(&self) -> bool {
        // Un serveur de groupe n'accepte pas de demande à rejoindre : seuls ses membres y entrent (docs/hearth.md § 2).
        self.share.current().is_some() && !self.authz.access().serving_group()
    }
    fn is_allowed(&self, key: &PeerKey) -> bool {
        self.authz.may_join(key)
    }
    fn grant(&self, key: &PeerKey) {
        self.authz.access().allow_friend(key, crate::guest_pass::PassOrigin::Request);
    }
}
