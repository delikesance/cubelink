@AGENTS.md

# Propre à Claude Code

`AGENTS.md` (importé ci-dessus) et ce fichier priment sur `~/.claude/CLAUDE.md` et `~/.claude/rules/*` pour ce dépôt. Le code mode REPL du global s'applique entièrement.

## Code mode dans ce dépôt
- Explorer une fonctionnalité : UN script qui lit en parallèle Rust (`core/`, `p2p/`, `src-tauri/src/`), front (`src/`), `docs/contrats.md` et tests liés, garde tout en variables et rend une carte courte (`fichier:ligne`, qui appelle quoi). `cubelink-explore` seulement si cela dépasse un script.
- `p2p/src/tunnel*` contient des octets nuls : `rg -a`.
- `cargo` : `.timeout(1800000)` sur la commande (premier build long), jamais deux `cargo` en parallèle.
- Les hooks lisent aussi le texte des scripts REPL : une commande interdite citée dans une chaîne (doc, prompt) bloque le script ; l'écrire en morceaux concaténés.
- Bug qui résiste à deux tentatives : diagnostic `agy` high autorisé (voir le global).

## Relecture et délégation
- Relecture : changement de plus de ~100 lignes, ou touchant un domaine de la section Sécurité d'`AGENTS.md` → `cubelink-review` (il reçoit le diff, pas ta conclusion ; il vérifie aussi la section Simplicité) ; corriger ce qui est réel, sans nouvelle passe. Sinon, relire soi-même. Cette relecture remplace l'audit `agy` sur diff et sécurité.
- Par défaut, faire soi-même (prime sur `rules/agents.md`). Déléguer sans attendre de « go », seulement du travail indépendant :
  - recherche large ou lecture de docs : `cubelink-explore` ;
  - plusieurs chantiers sans fichier commun : 2 à 4 `cubelink-dev` (6 au maximum), lancés dans un même script, chacun dans son worktree ; plan annoncé en une note (tâches, fichiers de chacun).
- Worktree d'un coéquipier (`isolation: "worktree"`) : il part de `origin/main`, pas de la branche courante. Première consigne du prompt : `git reset --hard <branche du chantier>` dans son worktree. Puis `CARGO_BUILD_JOBS=3` devant cargo, et pour le front un lien symbolique vers le `node_modules` du dépôt principal.
- Un fichier n'a qu'un propriétaire. Le lead prépare d'abord les fichiers partagés (liste dans `AGENTS.md`).
- Prompt d'un coéquipier : objectif, fichiers autorisés, test ciblé, critère d'arrêt (« corrige une fois, puis rapporte »). `verify.sh --pr` et tests réels : le lead, une fois, à la fin.
- Chantier qui traîne ou corrections qui bouclent : repartir avec UN seul agent très cadré.
- Modèles : `haiku`/`low` pour la recherche mécanique, `sonnet`/`medium` pour coder, `sonnet`/`high` pour le débogage difficile et la relecture. Opus seulement à la demande de l'utilisateur. Toujours fixer `model` et `effort` hors `.claude/agents/`.
- Synthèse du lead : fichiers modifiés, décisions prises seul, risques, tests réels faits et restants, PR.

## Coût et durée
Chaque appel relit tout le contexte : le coût suit sa taille multipliée par le nombre d'appels (mesures : mémoire `cout-lenteur-workflow`).
- Une session = un chantier : PR ouverte avec auto-merge, synthèse, fin. Le chantier suivant part d'une session neuve (`/clear`).
- Jamais d'attente en boucle (`Poll`, `sleep`, `gh pr checks --watch`) sur la CI, un build ou un sous-agent sans travail à faire pendant ce temps : chaque réveil relit tout le contexte.
- Lire peu : `rg`, extraits, `preview` ; garder les sorties longues dans des variables.
- Modèle de session : Sonnet par défaut pour ce dépôt (`.claude/settings.local.json`) ; `/model opus` pour la conception ou un bug coriace.

## Mémoire
En fin de chantier, enregistrer ce qui n'est pas dans le code (décision non évidente, piège, statut d'une preuve réelle), en mettant à jour une note existante plutôt qu'en créant un doublon.
