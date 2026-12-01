# Cubelink — Instructions Projet

Lanceur Minecraft P2P entre amis (**Tauri 2** + **Rust** workspace `core/`, `p2p/`, `host/`, `src-tauri/` + **React 19 / TypeScript 7 / Vite 8** + **Playwright** `e2e/`).

## Commandes de Build, Lint & Vérification
- **Vérification rapide (après édition)** : `bash scripts/verify.sh --quick` (`tsc --noEmit`, `vitest run`, `cargo check -p <crate>` sur les crates touchées ; utilise `.git/cubelink-verify.stamp`).
- **Vérification complète (avant commit / PR)** : `bash scripts/verify.sh --full` (`cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `tsc --noEmit`, `vitest run`, `cargo deny check` si installé).
- **Tests ciblés** : `cargo test -p <crate> --lib <module>` (Rust) | `npx vitest run <fichier>` (Frontend).
- **Bindings TypeScript (Specta)** : `npm run bindings` (`CUBELINK_WRITE_BINDINGS=1 cargo test -p cubelink --lib bindings::`).
- **Build & Lint front** : `npm run build` (`tsc --noEmit && vite build`) | `npm run lint` (`tsc --noEmit`).
- **E2E Playwright** : `npm run e2e` (ou `CUBELINK_E2E_SKIP_BUILD=1 npm run e2e` pour réutiliser le binaire existant).

## Architecture & Carte du Dépôt
- `core/` (`cubelink-core`) : authentification Microsoft/Minecraft, instances, loaders, Hearth serveur, mods/mrpack.
- `p2p/` (`cubelink-p2p`) : transport Iroh/QUIC, baux Hearth, transfert de fichiers, sauvegarde d'identité chiffrée.
- `host/` (`cubelink-host`) : la Scène (Windows Win32 et Linux X11).
- `src-tauri/` (`cubelink`) : commandes/événements Tauri 2, backend Iroh, bindings Specta.
- `src/` : UI React 19, services (`src/services/bindings.ts` généré, `src/services/fake.ts`).
- `docs/` : `architecture.md`, `contrats.md`, `ux-guidelines.md`, `release.md`, `taches-agents.md`.

## Contraintes Négatives & Conventions Clés (Ne Jamais Casser)
- **Contrats Tauri** : toute modification d'une commande ou d'un événement Tauri DOIT mettre à jour `docs/contrats.md`, `src/services/bindings.ts` (`npm run bindings`) et `src/services/fake.ts` dans le même commit.
- **Git & Branches** : jamais de commit ni de push direct sur `main` ou `canary`. Toujours travailler sur `<type>/<sujet-court>` issue de `origin/canary` (`feat`, `fix`, `chore`, `docs`, `refactor`). PR vers `canary` uniquement ; commits en français (`type: sujet`).
- **Zéro trace IA** : aucune mention d'IA (`Co-Authored-By`, « généré par », emoji robot) dans les commits, PR ou le code.
- **Bureau & Processus** : aucune entrée souris/clavier réelle, vol de focus ou capture du bureau. Ne jamais lancer `host/tests/` ou `E2E_REAL*` sans demande explicite. Jamais `pkill java` ni `taskkill /IM java.exe` (tuer uniquement le PID exact lancé par un test). Supprimer tout dossier `target/lead` temporaire après usage.
- **TDD & Modularité** : écrire le test avant l'implémentation. Privilégier des fichiers concis à responsabilité unique (viser < 200 lignes, max ~400 lignes pour les nouveaux modules).
- **Modèles** : utiliser uniquement la famille Gemini 4 (`Neon`, `Hydrogen`, `Carbon`) ou Claude 5.5 (plan payant). Modèles bannis au 30 nov. 2026 : `Argon`, `Gemini 3.8 Flash`, `GPT-OSS-120b`, `Claude 4.6`.
