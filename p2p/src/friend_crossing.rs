//! Demandes d'ami croisées : deux amis collent chacun le code de l'autre et envoient leur demande en même temps.
//!
//! C'est ce qui ouvre le passage quand aucun des deux n'est joignable de l'extérieur (pare-feu, box fermée) : chacun
//! envoie des paquets vers l'autre, chaque pare-feu croit voir la réponse à une connexion sortie et la laisse entrer
//! (perçage simultané). Quand une demande arrive d'un pair à qui nous en envoyons une, une seule doit survivre :
//! - la nôtre n'a pas encore joint le pair : on arrête de le composer, la sienne est gardée ;
//! - les deux connexions ont abouti : la demande de la plus petite clé publique est gardée, des deux côtés.

/// Ce que fait le côté qui reçoit une demande, selon sa propre demande sortante vers le même pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Crossing {
    /// Aucune demande sortante vers ce pair : cas ordinaire.
    None,
    /// Notre demande compose encore : on l'arrête et on reçoit la sienne.
    StopDialing,
    /// Les deux ont abouti et notre clé est la plus petite : on garde la nôtre, la sienne est refusée.
    KeepMine,
    /// Les deux ont abouti et sa clé est la plus petite : on retire la nôtre et on reçoit la sienne.
    YieldMine,
}

/// Pur : décision pour une demande reçue de `peer`. `outgoing_connected` : `None` sans demande sortante vers lui,
/// sinon vrai si notre connexion vers lui a abouti.
pub fn crossing(outgoing_connected: Option<bool>, me: &[u8; 32], peer: &[u8; 32]) -> Crossing {
    match outgoing_connected {
        None => Crossing::None,
        Some(false) => Crossing::StopDialing,
        Some(true) if me < peer => Crossing::KeepMine,
        Some(true) => Crossing::YieldMine,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sans_demande_sortante_rien_ne_change() {
        assert_eq!(crossing(None, &[1; 32], &[2; 32]), Crossing::None);
    }

    #[test]
    fn une_demande_qui_compose_cede_toujours() {
        assert_eq!(
            crossing(Some(false), &[1; 32], &[2; 32]),
            Crossing::StopDialing
        );
        assert_eq!(
            crossing(Some(false), &[2; 32], &[1; 32]),
            Crossing::StopDialing
        );
    }

    #[test]
    fn deux_connexions_abouties_une_seule_demande_survit() {
        let (a, b) = ([1; 32], [2; 32]);
        // Vu de A (petite clé) puis de B : les deux gardent la demande de A.
        assert_eq!(crossing(Some(true), &a, &b), Crossing::KeepMine);
        assert_eq!(crossing(Some(true), &b, &a), Crossing::YieldMine);
    }
}
