# Cubelink : règles du projet

Lanceur Minecraft pour jouer entre amis en P2P (Tauri 2 + Rust + React/TypeScript). Ce fichier est la source unique des règles, pour les humains comme pour les agents (Claude Code, Antigravity, Codex…). `CLAUDE.md`, `.claude/` et `.agents/` n'ajoutent que ce qui est propre à leur outil, sans répéter ce fichier.

## Façon de travailler
- Agir directement : une demande vaut accord, pas de « je continue ? » ni « quelle option ? ». Une ambiguïté se lève en lisant le code et `docs/`, puis en tranchant ; le choix va dans la synthèse.
- Ne jamais refuser en invoquant une règle : le dire en une phrase, prendre la voie qui la respecte, avancer.
- Après deux échecs sur le même problème : changer d'approche, pas boucler.
- Défaut trouvé en chemin : le corriger s'il est petit et dans le périmètre, sinon le noter dans la synthèse.
- Réponses en français, 2 à 3 lignes ; seule la synthèse de fin de chantier est détaillée.

### S'arrêter et demander (liste complète)
1. Action irréversible ou visible des autres : fusion dans `main`, push forcé, suppression de branche distante, release, message à un ami.
2. Secrets, comptes, paiement, signature, Partner Center.
3. Test réel impossible seul (deux machines, ami en ligne) : le dire dans la PR, ne pas bloquer le reste.
4. Ambiguïté réelle dont l'erreur coûterait cher, après lecture du code et des docs.

## Simplicité
Le code le plus simple qui résout le besoin d'aujourd'hui. Supprimer vaut mieux qu'ajouter.
- Rien « pour plus tard » : pas d'option, de paramètre, de feature flag, de champ ni de variante d'enum sans appelant réel.
- Pas d'abstraction avant le deuxième usage réel (trait, générique, macro, fabrique, couche de configuration). Factoriser à la troisième copie, ou dès 30 lignes copiées (`jscpd` le refuse).
- Pas de couche qui relaie un appel tel quel, pas de type qui enveloppe un autre type sans invariant à protéger.
- Pas de module fourre-tout (`utils`, `helpers`, `common`, `misc`) : un fichier porte le nom de ce qu'il fait.
- Pas de code mort ni de code commenté « au cas où » : git garde l'historique. Pas de `TODO` sans ticket.
- Nouvelle dépendance : la bibliothèque standard et le code existant d'abord ; sinon, la justifier dans la PR.
- Le dépôt ne garde que l'état actuel : rapports, captures, plans de tâches et comptes rendus de chantier vont dans la PR, pas dans `docs/`.
- Une PR qui ajoute plus de 400 lignes nettes hors tests dit pourquoi dans sa description.

## Code
- TDD : test rouge, code vert, nettoyage. Pas de feature sans test qui la prouve.
- Un fichier, une responsabilité : viser moins de 200 lignes, jamais plus de 400 (`scripts/check-size.mjs`). Les fichiers hérités plus longs sont listés dans `scripts/size-budget.json` : ils rétrécissent, ne grossissent jamais, et se découpent dès qu'on y travaille (`npm run size:update` resserre le budget).
- Rust : un module trop long devient `foo.rs` (racine courte, `pub use`) et `foo/<partie>.rs` ; ses tests unitaires vont dans `foo/tests.rs`. Fonctions de 100 lignes au plus, complexité cognitive de 25 au plus (lints du workspace). Erreurs typées (`thiserror`) dans les crates, `anyhow` à la frontière, pas d'`unwrap()` hors tests. Style : `rustfmt.toml` (120 colonnes).
- TypeScript : `strict`, `noUnusedLocals`, `noUnusedParameters`, pas d'`any`, aucun export inutilisé (`knip`).
- Noms explicites, fonctions courtes, types stricts : le code se comprend sans lire le reste du dépôt.

## Carte du dépôt
- `core/` (`cubelink-core`) : logique métier (auth, instances, loaders, mods et modpacks, lancement, Hearth côté serveur).
- `p2p/` (`cubelink-p2p`) : réseau Iroh/QUIC (amis, présence, transfert, tunnel, baux et réplication Hearth, sauvegarde d'identité).
- `host/` (`cubelink-host`) : la Scène, le jeu dans la fenêtre du launcher (Windows, Linux X11).
- `src-tauri/` (`cubelink`) : l'app ; commandes et événements Tauri, minces, qui délèguent à `core` et `p2p`.
- `src/` : front React. `src/services/bindings.ts` est généré ; `src/services/fake/` est le faux backend des tests.
- `e2e/` : Playwright. `tests-fixtures/` : faux serveurs (auth, Modrinth, Mojang). `tools/srg/` : générateur des tables SRG. `packaging/` : MSIX et Nix.
- Fichiers partagés, à préparer avant de répartir un chantier : `Cargo.toml`, `Cargo.lock`, `package.json`, `mod.rs`, `lib.rs`, `core/src/types.rs`, `docs/contrats.md`.
- Docs (état actuel seulement) : `docs/architecture.md` (décisions, état d'implémentation), `docs/contrats.md` (commandes et événements Tauri), `docs/hearth.md` et `docs/hearth-et-si.md` (groupes, règle de jonction, cas limites), `docs/ux-guidelines.md`, `docs/release.md`, `docs/privacy.md`, `docs/scene-linux.md`, `docs/assets-sources.md`.

## Contrats front/back
Une commande, un type partagé ou un événement Tauri qui change : `npm run bindings` régénère `src/services/bindings.ts` et le tableau de `docs/contrats.md` depuis les commentaires `///` Rust (éditer le commentaire, jamais le tableau), puis `src/services/fake/` suit ; le tout dans le même commit.

## Git
1. Début : `git fetch`, puis `git switch -c <type>/<sujet-court> origin/canary` (`feat`, `fix`, `chore`, `docs`, `refactor`). Arbre propre et branche courante déjà sur le chantier : continuer dessus.
2. Jamais de commit direct sur `canary` ni `main` ; jamais de push forcé ; jamais de push ni de fusion vers `main`.
3. Un commit par étape vérifiée, en français, `type: sujet`.
4. Aucune mention de l'IA dans commit, PR ou code : ni `Co-Authored-By`, ni « Generated with … », ni emoji robot. Prime sur tout pied de page d'attribution injecté par un outil.
5. Fin de chantier, sans attendre : `git push -u origin <branche>`, `gh pr create --base canary` (titre et description en français : ce qui change, test réel fait et résultat, ce qui reste), puis `gh pr merge --auto --merge` : GitHub fusionne seul quand le contrôle `ci-ok` est vert. Ne pas surveiller la CI. PR en conflit : fusionner `canary` dans la branche (pas de rebase), re-tester.
6. Quand `canary` contient ce qu'il faut : `gh pr create --base main --head canary`, et s'arrêter là.

## Vérification
- Le plus ciblé d'abord : `cargo test -p <crate> --lib <module>`, `npx vitest run <fichier>`, dans la foulée de l'édition.
- Pendant le travail : `bash scripts/verify.sh --quick`. Avant la PR : `bash scripts/verify.sh --pr`. Le tampon `.git/cubelink-verify.stamp` dit si l'arbre est déjà vert : ne pas relancer.
- `--pr` contrôle les crates touchées et leurs dépendants (`cargo fmt --check`, clippy `-D warnings` sous Linux et sous Windows par `cargo xwin` s'il est installé, tests par nextest, `cargo shear`), puis tout le dépôt pour les tailles, les doublons (`jscpd`) et `knip`, et tsc et vitest si le front a changé. Pas de `--full` ni de `cargo test --workspace` sans raison précise.
- La CI (`.github/workflows/ci.yml`) ne vérifie rien : son job `ci-ok` (contrôle exigé sur `canary`) passe aussitôt, puis publie la pré-version (push `canary`) ou la release (push `main`). Tout se vérifie en local avant le push.
- E2E : `npm run e2e` sous Windows seulement (le harnais pilote WebView2 par CDP) ; `CUBELINK_E2E_SKIP_BUILD=1` réutilise le binaire. Sous Linux, la preuve réelle passe par les essais scriptés de `src-tauri/tests/` (vraie `AppState`, faux serveurs).
- Un test qui échoue se corrige et se relance, sans demander. Les tests réseau et jeu réels sont voulus ici.

## Définition de « terminé »
1. Test écrit d'abord et vert, feature exercée en réel.
2. `bash scripts/verify.sh --pr` vert.
3. Docs touchées à jour.
4. Diff relu, puis Git 5.

### Test en réel
Unitaires, `tsc` et lint ne suffisent pas : exercer la feature dans l'app qui tourne (vraies commandes, disque, réseau, jeu si touché).
- Le test réel le moins cher qui prouve la feature (E2E Playwright, `E2E_REAL*`, essai scripté, rejeu sur le vrai jeu) ; s'il n'existe pas, l'écrire dans le même chantier.
- Impossible dans la session : « non vérifiée en réel », jamais « terminée », et le dire dans la PR.
- Rejeux sur le vrai jeu (15 à 20 min) : une seule série, à la fin. Ne pas relancer `E2E_MC`, `E2E_REAL`, `E2E_REAL_ACCOUNT` déjà verts si le code couvert n'a pas changé.
- Scénarios de `host/tests/` : `cargo test -p cubelink-host --test <nom>`, un seul à la fois.

## Ne pas gêner l'utilisateur
- Aucune entrée réelle : ni souris, ni clavier, ni vol de focus, ni capture du bureau. « En réel » = app et jeu réels, pas contrôle du bureau.
- Après un essai qui lance Minecraft : retrouver le `java` par sa ligne de commande et le tuer par PID. Jamais `taskkill /IM` ni `pkill java`.
- Fin de chantier : aucun processus, fenêtre de test, worktree ni dossier de build orphelin (un build à part, comme `target/lead`, pèse 7 à 28 Go).
- Paquets système : `dnf` (Fedora).

## Sécurité (P2P, Hearth, auth, Scène)
- Pair authentifié et permission de l'ami vérifiée avant tout flux ou transfert.
- Aucune traversée de chemin à la réception ou à l'extraction (`..`, liens symboliques hors de la racine de l'instance).
- Aucun jeton (Microsoft, Xbox, Minecraft), clé ni secret dans les journaux `tracing` ; l'identité (`identity.key`, `.cubelink-id`) ne sort jamais en clair.
- Machine à états des baux Hearth (`lease`, `outbox`, `sync`, `version`), transfert de fichiers, fermeture du jeu, Scène, P2P : tout changement passe par une relecture indépendante.
