//! Serveurs de groupe (Hearth) de bout en bout : trois nœuds loopback (relais, découverte, magasins de blobs et
//! dossiers sur le disque). Seuls le serveur Minecraft (faux serveur : un écho TCP) et le lancement du jeu
//! (enregistré) sont remplacés ; ils ont leurs propres tests.
//!
//! Un module par sujet ; `support` porte les faux et les pairs de test. Scénario principal : `scenario`
//! (création, invitation, synchro, jeu, passation, bail expiré, « continuer sans », fourche).

#[path = "../common/mod.rs"]
mod common;

mod candidats;
mod continuer_sans;
mod cycle_serveur;
mod export_solo;
mod groupe_vie;
mod hote;
mod partie_mal_terminee;
mod scenario;
mod support;
mod versions;
