---
name: cubelink-verify
description: "Exécute la procédure de vérification officielle de Cubelink via scripts/verify.sh (--quick ou --full), inspecte le tampon .git/cubelink-verify.stamp et produit le rapport de validation obligatoire."
---

# Cubelink Verify

Utiliser cette skill avant de déclarer une tâche Cubelink terminée, avant un commit ou avant d'ouvrir une PR.
Note : les anciens fichiers `.agents/workflows/*.md` sont obsolètes depuis le 19 octobre 2026 ; utiliser `/migrate-workflows` si d'anciens workflows doivent être convertis en skills ou en scripts `/run-workflow`.

## Procédure
1. Après une modification ciblée : exécuter `bash scripts/verify.sh --quick` (`tsc --noEmit`, `vitest run`, `cargo check -p <crate>` sur les crates modifiées).
2. Avant commit final ou PR : exécuter `bash scripts/verify.sh --full` (`cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `tsc --noEmit`, `vitest run`, `cargo deny check` si installé).
3. Si le script affiche `déjà vert pour cet arbre` (tampon `.git/cubelink-verify.stamp`), citer cette ligne sans relancer inutilement.
4. Ne jamais exécuter `host/tests/` ni `E2E_REAL*` dans ce flux sans accord explicite de l'utilisateur.
5. En cas d'échec, rapporter la commande exacte et corriger uniquement le problème lié au chantier (ne jamais supprimer ou contourner un test).

## Vérification finale
- Commandes exactes exécutées et code de sortie.
- Liste des fichiers modifiés (`git status -s` / `git diff --stat`).
- Ce qui reste non vérifié (tests réels éventuels).
