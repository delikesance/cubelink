---
name: git-canary-flow
description: "Orchestre le cycle Git et Pull Request de Cubelink vers la branche canary : création de branche depuis origin/canary, scan de secrets, vérification complète (scripts/verify.sh --full) et ouverture de PR conforme sans trace d'IA."
---

# Workflow Git & PR vers Canary (Cubelink)

Utiliser cette skill pour démarrer proprement un chantier ou finaliser une branche vers `canary`.

## Étapes
1. **Démarrage** (si pas déjà sur une branche de chantier dédiée) :
   ```bash
   git fetch origin && git switch -c <type>/<sujet-court> origin/canary
   ```
   Types autorisés : `feat`, `fix`, `chore`, `docs`, `refactor`. Ne jamais commiter sur `canary` ou `main`.
2. **Contrôle secrets & hygiène** :
   - Vérifier l'absence de secrets ou tokens (ex. `bash .claude/hooks/scan-secrets.sh` si applicable) et l'absence de toute mention d'IA (`Co-Authored-By`, etc.) dans les diffs et messages.
3. **Vérification complète** :
   ```bash
   bash scripts/verify.sh --full
   ```
4. **Commit & PR vers `canary`** :
   - Messages en français au format `type: sujet`.
   - Pousser la branche et ouvrir la PR avec `gh pr create --base canary` en précisant les changements, les vérifications exécutées et ce qui n'a pas été testé en réel.
   - Ne jamais pousser ni fusionner directement dans `main`.
