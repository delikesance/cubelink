//! Ligne de commande du journal de lancement (`# programme arguments`), lisible ET relisible : un argument qui contient un
//! espace, un guillemet ou rien du tout est mis entre guillemets simples, de façon que `instance::split_args_shell(ligne, false)`
//! rende exactement le programme et ses arguments (le banc `scripts/scene-bench` relance ainsi la vraie commande).

/// Pure : `a` tel quel s'il est sûr, sinon entre guillemets simples (une apostrophe devient `'"'"'`).
pub fn quote_arg(a: &str) -> String {
    let plain = !a.is_empty() && !a.chars().any(|c| c.is_whitespace() || c == '\'' || c == '"');
    if plain {
        return a.to_string();
    }
    format!("'{}'", a.replace('\'', "'\"'\"'"))
}

/// Pure : `programme arg1 arg2…`, chaque élément passé par [`quote_arg`].
pub fn command_line(program: &str, args: &[String]) -> String {
    std::iter::once(program).chain(args.iter().map(String::as_str)).map(quote_arg).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instance::split_args_shell;

    fn round_trip(program: &str, args: &[&str]) {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let line = command_line(program, &args);
        let back = split_args_shell(&line, false).unwrap();
        assert_eq!(back[0], program, "{line}");
        assert_eq!(&back[1..], &args[..], "{line}");
    }

    #[test]
    fn un_argument_avec_espaces_reste_un_seul_argument() {
        // Argument réel de Fabric : sa valeur commence et finit par un espace.
        round_trip(
            "/usr/bin/java",
            &[
                "-Xmx4G",
                "-DFabricMcEmu= net.minecraft.client.main.Main ",
                "net.fabricmc.loader.impl.launch.knot.KnotClient",
            ],
        );
    }

    #[test]
    fn argument_vide_apostrophes_guillemets_et_chemin_windows() {
        round_trip(
            "C:\\Program Files\\Java\\bin\\java.exe",
            &["", "l'eau", "dit \"bonjour\"", "C:\\Users\\moi\\.minecraft"],
        );
    }

    #[test]
    fn un_argument_simple_n_est_pas_entoure() {
        assert_eq!(command_line("java", &["-cp".into(), "a.jar:b.jar".into()]), "java -cp a.jar:b.jar");
    }
}
