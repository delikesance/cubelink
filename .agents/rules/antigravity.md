---
trigger: always_on
description: "Antigravity : hygiène de contexte, quotas et modèles autorisés. Les règles du projet sont dans AGENTS.md."
---

# Antigravity sur Cubelink

Les règles du projet (code, simplicité, vérification, Git) sont dans `AGENTS.md` ; ce fichier ne garde que ce qui est propre à Antigravity.

## Contexte et quota
- `/plan` avant toute modification complexe ou multi-crates ; `/btw <question>` pour une question annexe en lecture seule.
- `/rewind` (CLI) ou Revert (App) dès une impasse, plutôt que d'empiler les essais ratés.
- `/compact <focus>` à chaque jalon ; `/clear` entre deux tâches sans lien ; `/context` et `/usage` pour surveiller.
- Au-delà de 150k à 250k tokens, le cache se dégrade : compacter ; ajuster `AGY_CLI_AUTO_COMPACT_OVERRIDE` (ex. `180000`) si besoin.
- `/boost`, `/swarm` et `/teamwork` seulement quand le gain le justifie (fort impact quota).

## Modèles (depuis le 30 novembre 2026)
- Autorisés : Gemini 4 (`Neon`, `Hydrogen`, `Carbon`), Claude Sonnet ou Opus 5.5.
- Interdits : `Argon`, `Gemini 3.8 Flash`, `GPT-OSS-120b`, `Claude 4.6`.
- Uniquement par les voies officielles d'Antigravity (aucun proxy ni wrapper OAuth tiers : risque 403 ou suspension).
