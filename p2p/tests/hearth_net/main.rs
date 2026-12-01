//! Hearth, réseau et stockage pour de vrai : trois endpoints iroh en loopback (relais désactivé), un vrai dossier de
//! monde de plusieurs Mo, de vrais fichiers de groupe sur le disque.
//!
//! Un module par sujet ; `support` porte les nœuds et utilitaires.
//!
//! Scénario : non-membre refusé -> création de groupe -> invitation -> rattrapage des opérations -> publication d'un
//! monde -> rapatriement et matérialisation (octets identiques) -> deuxième version où un seul fichier change et
//! seul ce blob voyage -> bail annoncé, expiré, relâché -> file d'envoi (entrée gardée, puis livrée) -> invitation
//! d'une longue chaîne (préfixe + rattrapage) -> rapatriement avec bascule de pair.
//! Test à part : une branche basse (n° 31 à 33 sous le seuil de numéro) est rattrapée par le repli complet.
//!
//! `cargo test -p cubelink-p2p --test hearth_net`

mod blobs_et_file;
mod etapes_groupe;
mod etapes_monde;
mod lower_branch;
mod scenario;
mod support;
