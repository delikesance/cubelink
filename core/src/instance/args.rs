//! Découpage et valeurs par défaut des arguments JVM.

/// Découpe façon shell : espaces hors guillemets = séparateurs, `'...'` littéral, `"..."` littéral
/// (sauf `\"` et `\\` si `backslash_escapes`), `\x` = `x` hors guillemets si `backslash_escapes`.
/// Les guillemets se collent au texte voisin (`-Dk="a b"` donne `-Dk=a b`) et `""` donne un argument vide.
/// Guillemet ou antislash final non fermé : erreur. Aucun shell n'est lancé : on fabrique seulement la liste.
pub fn split_args_shell(s: &str, backslash_escapes: bool) -> std::result::Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut has_token = false;
    let mut quote: Option<char> = None;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == q => quote = None,
            Some('"') if c == '\\' && backslash_escapes => match chars.next() {
                Some(n @ ('"' | '\\')) => cur.push(n),
                Some(n) => {
                    cur.push('\\');
                    cur.push(n);
                }
                None => return Err("guillemet non fermé".into()),
            },
            Some(_) => cur.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                has_token = true;
            }
            None if c == '\\' && backslash_escapes => {
                cur.push(chars.next().ok_or("antislash final")?);
                has_token = true;
            }
            None if c.is_whitespace() => {
                if has_token {
                    out.push(std::mem::take(&mut cur));
                    has_token = false;
                }
            }
            None => {
                cur.push(c);
                has_token = true;
            }
        }
    }
    if quote.is_some() {
        return Err("guillemet non fermé".into());
    }
    if has_token {
        out.push(cur);
    }
    Ok(out)
}

/// Les antislashs sont des échappements hors Windows ; sous Windows ils restent littéraux (`C:\Users\...`).
pub(super) const BACKSLASH_ESCAPES: bool = !cfg!(windows);

/// Découpe la chaîne d'arguments JVM (ou la commande d'enrobage) d'une instance, façon shell.
/// Une ancienne valeur mal fermée (impossible à enregistrer maintenant) retombe sur le découpage aux espaces.
pub fn split_jvm_args(args: &str) -> Vec<String> {
    split_args_shell(args, BACKSLASH_ESCAPES).unwrap_or_else(|_| args.split_whitespace().map(str::to_string).collect())
}

/// Arguments JVM par défaut hors Windows (Linux, macOS) : G1 réglé pour des pauses courtes. Le tas n'est pas réservé d'emblée
/// (pas de `-Xms` égal à la mémoire de l'instance) : mesuré le 2026-12-01, un pack léger utilise 0,35 Go sur 4 Go réservés,
/// ATM10 3,2 Go sur 8. Le tas grandit selon le besoin et revient au système au repos ([`idle_heap_release_args`]). Ils
/// précèdent `jvm_args` de l'instance (`user`) ; un ramasse-miettes choisi par l'utilisateur retire les réglages G1 (la
/// JVM refuse d'en avoir deux). Windows : aucun (inchangé).
pub fn default_jvm_args(windows: bool, java_major: Option<u32>, user: &[String]) -> Vec<String> {
    if windows {
        return Vec::new();
    }
    let user_gc = user.iter().any(|a| a.starts_with("-XX:+Use") && a.ends_with("GC"));
    let mut a = Vec::new();
    if !user_gc {
        a.extend(["-XX:+UseG1GC", "-XX:+ParallelRefProcEnabled", "-XX:MaxGCPauseMillis=130"].map(String::from));
        a.extend(idle_heap_release_args(java_major));
    }
    a.push("-XX:+DisableExplicitGC".into());
    a
}

/// G1 rend au système la mémoire inutilisée quand aucun nettoyage n'a eu lieu depuis une minute (jeu ou serveur au
/// repos). `G1PeriodicGCInterval` n'existe qu'à partir de Java 12 et une option inconnue empêche Java 8 de démarrer :
/// rien quand la version est inconnue ou plus ancienne.
pub fn idle_heap_release_args(java_major: Option<u32>) -> Vec<String> {
    match java_major {
        Some(m) if m >= 12 => vec!["-XX:G1PeriodicGCInterval=60000".into()],
        _ => Vec::new(),
    }
}
