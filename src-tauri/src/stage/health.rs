//! État publié de la Scène et santé de la session : replis successifs, coupure, remise à zéro.

use std::time::Duration;

use serde::Serialize;

/// Le jeu est « pret » quand il ne dit plus rien depuis ce delai (une fois textures et fenetre la).
pub const READY_QUIET: Duration = Duration::from_millis(2500);

/// Au-dela, on ouvre le rideau quoi qu'il arrive.
pub const READY_MAX: Duration = Duration::from_secs(90);

/// Replis de suite (un par lancement) au-dela desquels la Scene est coupee pour le reste de la session : sur cette machine
/// elle ne marche visiblement pas, inutile d'imposer le delai de garde a chaque lancement.
pub const MAX_FALLBACK_STREAK: u8 = 2;

/// Raison de repli qui ne compte pas comme un echec : c'est le launcher qui l'a demande (`GameHost::release`).
pub(super) const REASON_REQUESTED: &str = "requested";

/// Etat publie a l'interface (`stage://state`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default, specta::Type)]
pub struct StageState {
    /// Un jeu est rattache a la fenetre du launcher.
    pub attached: bool,
    /// La zone du jeu est celle qu'on voit (sinon : le launcher).
    pub game: bool,
    /// Le panneau « en jeu » est ouvert (bande de droite du jeu).
    pub panel: bool,
}

/// Evenement `stage://fallback` : le jeu du lancement en cours a quitte la Scene pour sa propre fenetre.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FallbackNotice {
    /// Identifiant stable de la raison (`FallbackReason::as_str`).
    pub reason: String,
    /// La Scene vient d'etre coupee pour le reste de la session (trop de replis de suite).
    pub session_off: bool,
}

/// Pur : compteur de sante de la Scene sur la session. Un lancement compte au plus une fois ; un lancement adopte sans repli
/// remet le compteur a zero (« consecutifs »).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Health {
    /// Raisons des replis de suite (une par lancement), dans l'ordre : c'est ce que le journal donne a la coupure.
    streak: Vec<String>,
    adopted: bool,
    fell_back: bool,
    off: bool,
}

/// Comment s'est terminee la tache de jeu, vu de la Scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// Le jeu etait dans la Scene : l'hote doit revenir au launcher.
    Staged,
    /// Le jeu avait quitte la Scene par un repli : l'hote est deja revenu au launcher.
    FellBack,
    /// Le jeu n'a jamais ete dans la Scene (ou sa fin a deja ete traitee).
    Outside,
}

impl Health {
    /// Un lancement commence dans la Scene.
    pub fn begin(&mut self) {
        self.adopted = false;
        self.fell_back = false;
    }

    pub fn adopted(&mut self) {
        self.adopted = true;
    }

    /// Repli du lancement en cours pour `reason` ; `counts` : c'est un echec (pas une demande du launcher). Si la Scene VIENT
    /// d'etre coupee pour la session : les raisons des replis qui l'ont decide, dans l'ordre.
    pub fn fallback(&mut self, counts: bool, reason: &str) -> Option<Vec<String>> {
        if self.fell_back {
            return None;
        }
        self.fell_back = true;
        if !counts || self.off {
            return None;
        }
        self.streak.push(reason.to_string());
        if self.streak.len() >= usize::from(MAX_FALLBACK_STREAK) {
            self.off = true;
            return Some(self.streak.clone());
        }
        None
    }

    /// Fin du lancement : seul un lancement reellement adopte et jamais replie efface les echecs precedents (un lancement qui
    /// echoue avant toute fenetre ne prouve rien). Vrai si ce lancement s'etait replie (rendu une seule fois).
    pub fn finish(&mut self) -> bool {
        if self.adopted && !self.fell_back {
            self.streak.clear();
        }
        self.adopted = false;
        std::mem::take(&mut self.fell_back)
    }

    /// La Scene est coupee pour la session (jusqu'a `reset` ou au redemarrage du processus).
    pub fn off(&self) -> bool {
        self.off
    }

    /// Le joueur redonne sa chance a la Scene : coupure levee, replis de suite oublies (il en faudra de nouveau
    /// `MAX_FALLBACK_STREAK` pour la recouper). Ne touche ni `adopted` ni `fell_back` : ils decrivent le lancement EN COURS,
    /// et `finish` doit en rendre le bon `Ending`.
    pub fn reset(&mut self) {
        self.streak.clear();
        self.off = false;
    }
}
