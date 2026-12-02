//! Progression affichée d'un « Rejoindre » qui reçoit en plusieurs passes.
//!
//! Après la réception, un filet relance une seconde réception pour les objets que l'index croit présents mais qui manquent
//! sur le disque (`commands_join::run_join`). Cette passe a son propre plan, plus petit : sans recalage, la barre
//! repartait de zéro (125 Mo reçus puis 46 Mo). Ici, la seconde passe est rapportée au total du premier plan et ne
//! descend jamais sous ce qui était déjà affiché.
use core_lib::types::TransferProgress;

/// Ce que la première passe affichait en dernier, et les totaux du premier plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shown {
    pub bytes: u64,
    pub files: u32,
    pub bytes_total: u64,
    pub files_total: u32,
}

impl Shown {
    pub fn from_last(last: Option<&TransferProgress>, bytes_total: u64, files_total: u32) -> Self {
        let (bytes, files) = last.map_or((0, 0), |p| (p.bytes_done, p.files_done));
        Self { bytes, files, bytes_total, files_total }
    }
}

/// Pure : une progression de la seconde passe, vue sur le total du premier plan (jamais en recul, jamais au-delà).
pub fn continue_from(p: TransferProgress, shown: Shown) -> TransferProgress {
    let left_bytes = p.bytes_total.saturating_sub(p.bytes_done);
    let left_files = p.files_total.saturating_sub(p.files_done);
    TransferProgress {
        bytes_done: shown.bytes_total.saturating_sub(left_bytes).max(shown.bytes).min(shown.bytes_total),
        bytes_total: shown.bytes_total,
        files_done: shown.files_total.saturating_sub(left_files).max(shown.files).min(shown.files_total),
        files_total: shown.files_total,
        ..p
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_lib::types::TransferPhase;

    fn p(bytes_done: u64, bytes_total: u64, files_done: u32, files_total: u32) -> TransferProgress {
        TransferProgress {
            phase: TransferPhase::Receiving,
            files_done,
            files_total,
            bytes_done,
            bytes_total,
            speed_bps: 7,
            error: None,
        }
    }

    const FIRST: Shown = Shown { bytes: 120, files: 5, bytes_total: 120, files_total: 5 };

    #[test]
    fn la_seconde_passe_ne_fait_jamais_reculer_la_barre() {
        // Première passe finie (120/120) ; la seconde re-reçoit 2 fichiers (48 octets) : 0, 20, puis 48 sur 48.
        for (done, files) in [(0, 0), (20, 0), (48, 2)] {
            let q = continue_from(p(done, 48, files, 2), FIRST);
            assert_eq!((q.bytes_done, q.bytes_total, q.files_done, q.files_total), (120, 120, 5, 5));
            assert_eq!(q.speed_bps, 7, "le reste de la progression est gardé");
        }
    }

    #[test]
    fn une_premiere_passe_inachevee_reprend_ou_elle_en_etait() {
        // Affiché : 80/120. Il reste 40 octets en 2 fichiers, que la seconde passe reçoit.
        let shown = Shown { bytes: 80, files: 3, ..FIRST };
        let start = continue_from(p(0, 40, 0, 2), shown);
        assert_eq!((start.bytes_done, start.files_done), (80, 3));
        let half = continue_from(p(20, 40, 1, 2), shown);
        assert_eq!((half.bytes_done, half.files_done), (100, 4));
        let end = continue_from(p(40, 40, 2, 2), shown);
        assert_eq!((end.bytes_done, end.files_done), (120, 5));
    }

    #[test]
    fn rien_d_affiche_avant_part_de_zero() {
        let shown = Shown::from_last(None, 120, 5);
        assert_eq!(continue_from(p(0, 120, 0, 5), shown).bytes_done, 0);
    }
}
