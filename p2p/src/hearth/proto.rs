//! Hearth : protocole réseau `cubelink/hearth/1` (voir `docs/hearth.md`, § 4).
//!
//! Même discipline que `invite.rs` et `presence.rs` :
//!
//! * l'émetteur est **toujours** `conn.remote_id()`, jamais un champ du message ;
//! * messages JSON bornés à [`MAX_MESSAGE_BYTES`] (64 Kio), un flux bidirectionnel par requête, délai de
//!   [`IO_TIMEOUT`] (10 s) ;
//! * un pair qui n'est pas membre du groupe visé (ou un groupe inconnu : même réponse, pour ne rien révéler) est
//!   **refusé sans un octet de réponse** : la connexion est fermée. Seule exception, `GroupInvite`, accepté d'un
//!   ami ;
//! * un membre dont la demande est invalide reçoit `Rejected { reason }` (texte borné) ;
//! * tout ce qui vient du pair est validé avant d'être confié au [`HearthDelegate`] (signatures, appartenance,
//!   tailles, nombre d'éléments).
//!
//! # Requêtes
//!
//! | Requête | Réponse | Usage |
//! |---|---|---|
//! | `Hello { group_id, op_seq, heads, complete_heads? }` | `Status { op_seq, heads, complete_heads?, lease? }` | état d'un membre (sonde, 60 s) |
//! | `GetOps { group_id, after }` | `Ops { ops, more }` | rattraper la chaîne (par pages) |
//! | `GetVersions { group_id, after_number }` | `Versions { versions, more }` | rattraper les en-têtes (par pages ; repli depuis 0 si une tête annoncée reste hors d'atteinte, voir `fetch_versions_reaching`) |
//! | `LeaseClaim { claim }` | `ClaimAck` ou `ClaimConflict { conflict }` | première phase de la prise du bail |
//! | `Lease { lease }` (signé) | `Ack` | annonce ou renouvellement du bail |
//! | `LeaseRelease { group_id, lease_id, last_seq, reason, version? }` | `Ack` | fin de partie (pierre tombale) |
//! | `GroupInvite { ops, total_ops, group_key }` | `Ack` | invitation (d'un ami) |
//! | `Propose { group_id, proposal }` / `Vote { group_id, proposal_id, sig }` | `Ack` | gouvernance asynchrone |
//! | `OfferVersion { version }` | `Ack` | « une nouvelle version existe » (file d'envoi) |
//! | `HaveVersion { group_id, version }` | `Have { complete }` ou `Rejected { reason: "refused:<code>" }` | le membre a-t-il l'en-tête **et** tous les blobs ? Un refus définitif (`refused:oversize`) arrête l'attente de l'émetteur |
//!
//! Écarts par rapport au tableau de la spec : `Propose` porte le `group_id` (une proposition n'en contient pas) ;
//! `Ops` et `Versions` portent `more` (une page tient dans 64 Kio) ; `GroupInvite` porte `total_ops` (voir
//! ci-dessous) ; `OfferVersion` et `HaveVersion` sont les deux messages de la file d'envoi (`outbox.rs`) : l'offre
//! répond tout de suite, le membre rapatrie les blobs de son côté, puis l'émetteur sonde `HaveVersion` et ne retire
//! l'entrée de sa file qu'une fois le contenu **complet** chez le membre. Les blobs voyagent sur
//! [`HEARTH_BLOBS_ALPN`] (voir `sync.rs`), pas ici.
//!
//! # Invitation
//!
//! La chaîne d'opérations d'un vieux groupe peut dépasser 64 Kio : `GroupInvite` en porte un **préfixe** (de
//! l'opération 1 aussi loin que ça tient) et `total_ops`. L'invité rejoue le préfixe, puis rattrape la suite par
//! `GetOps` auprès de l'invitant (qui le reconnaît comme membre), avant de confier la chaîne complète au délégué.
//! Elle est acceptée d'un ami, ou d'un membre d'un groupe qu'on connaît déjà (renouvellement de la clé de groupe
//! après un `RemoveMember` : l'invitant n'est pas forcément notre ami). La clé de groupe voyage uniquement dans ce
//! message, sur la connexion QUIC authentifiée.

use std::time::Duration;

mod client;
mod delegate;
mod handler;
mod invite;
mod messages;
mod paging;
mod requests;
#[cfg(test)]
mod tests;

pub use client::{unresolved_heads, HearthConn, NetError};
pub use delegate::HearthDelegate;
pub use handler::HearthHandler;
pub use messages::{Page, Request, Response, Status};

/// ALPN du protocole Hearth.
pub const HEARTH_ALPN: &[u8] = b"cubelink/hearth/1";
/// ALPN des blobs du monde (iroh-blobs, magasin dédié à Hearth ; voir `sync.rs`).
pub const HEARTH_BLOBS_ALPN: &[u8] = b"cubelink/hearth/blobs/1";
/// Taille maximale d'un message, dans les deux sens.
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;
/// Délai pour lire une requête, la traiter et répondre.
pub const IO_TIMEOUT: Duration = Duration::from_secs(10);
/// Délai pour traiter une invitation (rattrapage de la chaîne compris).
pub const INVITE_TIMEOUT: Duration = Duration::from_secs(30);
/// Délai de connexion côté client.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Nombre maximal de têtes dans un `Hello` ou un `Status`.
pub const MAX_HEADS: usize = 64;
/// Éléments au plus dans une page d'opérations ou de versions.
pub const MAX_PAGE_ITEMS: usize = 256;
/// Part d'un message réservée aux éléments d'une page (le reste : enveloppe).
const PAGE_BUDGET: usize = 48 * 1024;
/// Requêtes traitées au plus par connexion.
const MAX_REQUESTS_PER_CONN: usize = 64;
/// Connexions Hearth servies en même temps.
const MAX_CONNECTIONS: usize = 64;
/// Texte d'une raison de rejet, en caractères.
const MAX_REASON_CHARS: usize = 200;

const CLOSE_DENIED: u32 = 1;
const CLOSE_BUSY: u32 = 3;
