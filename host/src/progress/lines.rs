//! Analyse des lignes de journal.

use super::tracker::Tracker;
use std::path::Path;

/// Ligne du jeu sans son horodatage `[hh:mm:ss] ` de tete.
pub fn line_body(line: &str) -> &str {
    let l = line.trim_end();
    let b = l.as_bytes();
    if b.len() > 11
        && b[0] == b'['
        && b[3] == b':'
        && b[6] == b':'
        && b[9] == b']'
        && b[10] == b' '
        && [1, 2, 4, 5, 7, 8].iter().all(|i| b[*i].is_ascii_digit())
    {
        &l[11..]
    } else {
        l
    }
}

/// Bruit repete qui ne doit pas compter comme de l'activite du jeu : l'avertissement SDL 3 « Failed to synchronize SDL window » (une
/// fois par image tant qu'une synchronisation de fenetre echoue), ou une ligne identique a la precedente, horodatage mis a part.
pub fn is_noise(body: &str, last: Option<&str>) -> bool {
    body.contains("Failed to synchronize SDL window") || last == Some(body)
}

/// Passe `line` au suivi du lancement ; vrai si c'etait du bruit (analysee mais sans compter comme activite).
pub fn feed_tracker(t: &mut Tracker, last_body: &mut Option<String>, line: &str) -> bool {
    let body = line_body(line);
    let noise = is_noise(body, last_body.as_deref());
    if last_body.as_deref() != Some(body) {
        *last_body = Some(body.to_string());
    }
    if noise {
        t.feed_line_quiet(line);
    } else {
        t.feed_line(line);
    }
    noise
}

/// Nombre de `.jar` du dossier des mods (0 s'il est illisible).
pub fn count_jars(dir: &Path) -> u32 {
    std::fs::read_dir(dir).map_or(0, |d| {
        d.filter_map(|e| e.ok()).filter(|e| e.path().extension().is_some_and(|x| x == "jar")).count() as u32
    })
}
