//! Lecture de la sortie du serveur : fonctions pures sur les lignes de journal.

/// Message d'une ligne de journal, sans l'horodatage, le fil et le niveau.
///
/// Formats rencontrés : `[12:00:00] [Server thread/INFO]: Done (…)` (vanilla, Forge, NeoForge) et
/// `[12:00:00] [Server thread/INFO] (Minecraft) Done (…)` (Fabric, Quilt). Une ligne sans ce préfixe est rendue telle
/// quelle. Un message de chat (`<Alice> Done (`) garde son `<Alice>` : il ne ressemble donc à aucune confirmation.
pub fn log_message(line: &str) -> &str {
    let line = line.trim_end_matches(['\r', '\n']);
    let mut rest = line;
    if rest.starts_with('[') {
        // Deux groupes entre crochets : l'heure, puis `fil/NIVEAU`.
        let mut after = rest;
        let mut groups = 0;
        while groups < 2 && after.starts_with('[') {
            match after.find(']') {
                Some(i) => {
                    after = after[i + 1..].trim_start_matches(' ');
                    groups += 1;
                }
                None => return line,
            }
        }
        if groups < 2 {
            return line;
        }
        rest = after;
        // Nom du logger : `(Minecraft) ` ou `[Minecraft]` selon le loader, puis éventuellement `:`.
        if rest.starts_with('(') {
            if let Some(i) = rest.find(')') {
                rest = rest[i + 1..].trim_start_matches(' ');
            }
        }
        rest = rest.strip_prefix(':').unwrap_or(rest).trim_start_matches(' ');
    }
    rest
}

/// Le serveur est prêt : `Done (12.3s)! For help, type "help"`.
pub fn is_ready_line(line: &str) -> bool {
    log_message(line).starts_with("Done (")
}

/// Fin de `save-all flush` : `Saved the game` (1.13+) ou `Saved the world` (plus ancien).
pub fn is_saved_line(line: &str) -> bool {
    let m = log_message(line);
    m.starts_with("Saved the game") || m.starts_with("Saved the world")
}

/// Fin de `save-off` : `Automatic saving is now disabled`, ou `Saving is already turned off` (déjà coupée).
pub fn is_save_off_line(line: &str) -> bool {
    let m = log_message(line);
    m.starts_with("Automatic saving is now disabled") || m.starts_with("Saving is already turned off")
}

/// Fin de `save-on` : `Automatic saving is now enabled`, ou `Saving is already turned on`.
pub fn is_save_on_line(line: &str) -> bool {
    let m = log_message(line);
    m.starts_with("Automatic saving is now enabled") || m.starts_with("Saving is already turned on")
}

/// Cherche dans la sortie d'un démarrage raté le mod probablement en cause (heuristique, pour l'affichage).
///
/// Reconnaît : `provided by 'id'` (Fabric, échec d'un point d'entrée), `Mod 'Nom' (id)` (Fabric, dépendances),
/// `Mod ID: 'id'` (Forge, NeoForge), `Mixin apply for mod id failed` et `Failed to load mod id`.
pub fn diagnose_failure(lines: &[String]) -> Option<String> {
    for raw in lines {
        let m = log_message(raw);
        let found = between(m, "provided by '", "'")
            .map(|id| format!("{id} (point d'entrée en échec)"))
            .or_else(|| {
                let name = between(m, "Mod '", "'")?;
                let tail = &m[m.find("Mod '")? + 5 + name.len() + 1..];
                let id = between(tail.trim_start(), "(", ")").filter(|i| !i.contains(' '));
                Some(match id {
                    Some(id) => format!("{name} ({id})"),
                    None => name.to_string(),
                })
            })
            .or_else(|| between(m, "Mod ID: '", "'").map(str::to_string))
            .or_else(|| word_after(m, "Mixin apply for mod "))
            .or_else(|| word_after(m, "Failed to load mod "));
        if let Some(f) = found.filter(|f| !f.is_empty() && f.len() <= 120) {
            return Some(f);
        }
    }
    None
}

pub(super) fn between<'a>(s: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let i = s.find(start)? + start.len();
    let j = s[i..].find(end)?;
    Some(&s[i..i + j])
}

pub(super) fn word_after(s: &str, prefix: &str) -> Option<String> {
    let i = s.find(prefix)? + prefix.len();
    let w: String = s[i..].chars().take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.')).collect();
    (!w.is_empty()).then_some(w)
}
