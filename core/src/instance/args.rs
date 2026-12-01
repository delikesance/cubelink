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

/// Arguments JVM par défaut hors Windows (Linux, macOS) : tas fixe et G1 réglé pour des pauses courtes, afin d'éviter les
/// saccades dues à la croissance du tas. Ils précèdent `jvm_args` de l'instance (`user`). La JVM refuse de démarrer si un
/// `-Xms` dépasse le `-Xmx` final ou si deux ramasse-miettes sont choisis : le tas fixe est donc omis quand l'utilisateur
/// règle lui-même `-Xms`/`-Xmx`, et les réglages G1 quand il choisit un ramasse-miettes. Windows : aucun (inchangé).
pub fn default_jvm_args(windows: bool, ram_mb: u32, user: &[String]) -> Vec<String> {
    if windows {
        return Vec::new();
    }
    let user_heap = user.iter().any(|a| a.starts_with("-Xms") || a.starts_with("-Xmx"));
    let user_gc = user.iter().any(|a| a.starts_with("-XX:+Use") && a.ends_with("GC"));
    let mut a = Vec::new();
    if !user_heap {
        a.push(format!("-Xms{ram_mb}M"));
    }
    if !user_gc {
        a.extend(["-XX:+UseG1GC", "-XX:+ParallelRefProcEnabled", "-XX:MaxGCPauseMillis=130"].map(String::from));
    }
    a.push("-XX:+DisableExplicitGC".into());
    a
}
