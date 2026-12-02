//! Types partagés entre `core`, `p2p` et `src-tauri`. Propriété : team lead.
//! Les agents ne modifient pas ce fichier : ils demandent un changement au team lead.

mod error;
mod hearth;
mod instance;
mod manifest;
mod settings;
mod social;

pub use error::*;
pub use hearth::*;
pub use instance::*;
pub use manifest::*;
pub use settings::*;
pub use social::*;

#[cfg(test)]
mod tests;
