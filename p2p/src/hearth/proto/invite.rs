//! Côté serveur : traitement d'une invitation (`GroupInvite`).

use iroh::EndpointAddr;

use crate::hearth::model::{SignedOp, MAX_OPS};
use crate::hearth::store::GroupKey;
use crate::presence::PeerKey;

use super::handler::{rejected, Served};
use super::{HearthConn, HearthHandler, Response};

impl HearthHandler {
    pub(super) async fn handle_invite(
        &self,
        from: PeerKey,
        addr: &EndpointAddr,
        ops: Vec<SignedOp>,
        total_ops: u64,
        key: GroupKey,
    ) -> Served {
        let d = &self.inner.delegate;
        let Some(first) = ops.first() else { return rejected("chaîne vide") };
        let group = match &first.op {
            crate::hearth::model::GroupOp::Create { id, .. } => *id,
            _ => return rejected("la chaîne doit commencer par la création du groupe"),
        };
        // Un ami, ou un membre d'un groupe qu'on connaît déjà (renouvellement de clé).
        if !(d.is_friend(&from) || self.member_state(&group, &from).is_some()) {
            return Served::Deny;
        }
        let total = match usize::try_from(total_ops) {
            Ok(t) if (ops.len()..=MAX_OPS).contains(&t) => t,
            _ => return rejected("nombre d'opérations invalide"),
        };
        let mut state = match crate::hearth::model::replay(&ops) {
            Ok(s) => s,
            Err(e) => return rejected(e),
        };
        let mut chain = ops;
        if chain.len() < total {
            // Rattrape la suite auprès de l'invitant (il nous a déjà ajoutés à sa chaîne).
            let conn = match HearthConn::connect(&self.inner.endpoint, addr.clone()).await {
                Ok(c) => c,
                Err(e) => return rejected(format!("rattrapage impossible : {e}")),
            };
            while chain.len() < total {
                let page = match conn.get_ops(&group, state.op_seq).await {
                    Ok(p) => p,
                    Err(e) => return rejected(format!("rattrapage impossible : {e}")),
                };
                if page.items.is_empty() {
                    return rejected("chaîne incomplète");
                }
                for op in page.items {
                    if chain.len() >= total {
                        break;
                    }
                    if let Err(e) = state.apply(&op) {
                        return rejected(e);
                    }
                    chain.push(op);
                }
            }
            if chain.len() != total || state.op_seq != total as u64 {
                return rejected("chaîne incohérente");
            }
        }
        let me: PeerKey = *self.inner.endpoint.id().as_bytes();
        if !state.is_member(&me) {
            return rejected("tu ne fais pas partie de ce groupe");
        }
        if !state.is_member(&from) {
            return rejected("l'invitant ne fait pas partie du groupe");
        }
        match d.on_invite(from, chain, key) {
            Ok(()) => Served::Reply(Response::Ack),
            Err(e) => rejected(e),
        }
    }
}
