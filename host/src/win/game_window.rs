//! Appels SYNCHRONES vers la fenetre du jeu, sur UN fil dedie.
//!
//! Changer le style, le proprietaire ou la decoupe d'une fenetre envoie un message a son fil et attend la reponse ; or le jeu ne
//! pompe pas ses messages pendant qu'il cree son contexte graphique ou charge ses ressources. Ces appels ne partent donc jamais du
//! fil de l'interface (le launcher « ne repondrait plus ») ni du fil de surveillance (l'adoption suivante attendrait) : ils sont mis
//! en file ici et executes dans l'ordre. Les appels deja asynchrones (`SWP_ASYNCWINDOWPOS`, `PostMessageW`) restent chez l'appelant.
//!
//! C'est aussi ici qu'une fenetre est RENDUE au jeu (repli) : meme fil, donc toujours APRES les corrections deja en file, et toute
//! commande arrivee ensuite pour une fenetre rendue est ignoree (`ours`).

mod adoption;
mod commands;
mod fix;
mod giveback;
mod origin;
mod region;
mod requests;
mod serve;

pub(super) use adoption::{announce, hide_from_taskbar};
pub(super) use commands::Cmd;
pub(super) use origin::{Origin, Returned, FRAME_BITS, STRIP};
#[cfg(test)]
use region::region_step;
pub(super) use requests::{adopt, clear_region, foreground, hide, place, release, request_fix, rescue, show};
pub(super) use serve::spawn;

#[cfg(test)]
mod tests {
    use super::region_step;

    #[test]
    fn glissement_de_la_bande() {
        assert_eq!(region_step(0, 380, 0.0), 0);
        assert_eq!(region_step(0, 380, 1.0), 380);
        assert_eq!(region_step(380, 0, 1.0), 0);
        assert_eq!(region_step(0, 380, 2.0), 380, "borne");
        // sortie douce : a mi-temps, deja bien plus de la moitie du chemin
        assert!(region_step(0, 380, 0.5) > 300);
        assert!(region_step(380, 0, 0.5) < 80);
        // monotone
        let v: Vec<i32> = (0..=10).map(|i| region_step(0, 380, i as f32 / 10.0)).collect();
        assert!(v.windows(2).all(|p| p[0] <= p[1]), "{v:?}");
    }
}
