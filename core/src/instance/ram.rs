//! Mémoire allouée au jeu : calcul automatique et réserve du serveur Hearth.

use super::*;

/// RAM physique laissée à Windows et aux autres programmes dans le calcul automatique.
pub(super) const AUTO_RESERVE_MB: u64 = 4096;
/// Plancher du calcul automatique, même sur un PC très juste.
pub(super) const AUTO_FLOOR_MB: u32 = 1024;

/// Mémoire « Automatique » (Mo) : 2 Go sans mod, 4 Go sous 100 mods, 6 Go sous 250, 8 Go au-delà ; plafonnée à la RAM
/// physique moins 4 Go (plancher 1 Go : un petit PC garde de quoi lancer le jeu), arrondie à 256 Mo. RAM inconnue :
/// pas de plafond. Rien n'est enregistré : le calcul suit le PC et le modpack à chaque lancement.
pub fn auto_ram_mb(mod_count: u32, physical_mb: Option<u64>) -> u32 {
    let tier: u32 = match mod_count {
        0 => 2048,
        1..=99 => 4096,
        100..=249 => 6144,
        _ => 8192,
    };
    let capped = match physical_mb {
        Some(p) => u64::from(tier).min(p.saturating_sub(AUTO_RESERVE_MB)) as u32,
        None => tier,
    };
    (capped.max(AUTO_FLOOR_MB) / 256 * 256).clamp(MIN_RAM_MB, MAX_RAM_MB)
}

/// RAM réellement donnée au jeu : celle de l'instance si elle en a une ; sinon la valeur globale des paramètres ; sinon
/// (global « Automatique », `RAM_AUTO`) le calcul `auto_ram_mb` sur le nombre de mods et la RAM physique.
pub fn effective_ram_mb(instance_mb: u32, global_mb: u32, mod_count: u32, physical_mb: Option<u64>) -> u32 {
    if instance_mb != RAM_DEFAULT {
        instance_mb
    } else if global_mb != RAM_AUTO {
        global_mb
    } else {
        auto_ram_mb(mod_count, physical_mb)
    }
}

/// Réserve laissée au système quand l'hôte Hearth fait tourner le serveur ET le client sur le même PC.
pub(super) const HOST_RESERVE_MB: u64 = 3072;

/// Mémoire du serveur Hearth (Mo) : la valeur voulue bornée de 1 à 8 Go, puis réduite pour que serveur + client tiennent
/// dans la RAM physique moins 3 Go (docs/hearth.md § 6.6). Le client garde sa part ; plancher 1 Go, arrondi à 256 Mo.
/// RAM illisible : pas de réduction.
pub fn hearth_server_ram_mb(wanted_mb: u32, client_mb: u32, physical_mb: Option<u64>) -> u32 {
    let wanted = wanted_mb.clamp(1024, 8192);
    let capped = match physical_mb {
        Some(p) => u64::from(wanted).min(p.saturating_sub(u64::from(client_mb) + HOST_RESERVE_MB)) as u32,
        None => wanted,
    };
    capped.max(1024) / 256 * 256
}
