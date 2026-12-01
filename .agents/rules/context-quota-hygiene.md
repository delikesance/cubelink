---
trigger: always_on
description: "Hygiène de contexte, gestion des quotas Gemini 4, boucles de vérification et migration des modèles au 30 novembre 2026."
---

# Hygiène de Contexte, Quotas & Vérification

## Boucle de vérification obligatoire
- Toujours terminer chaque prompt de travail sur le code par une **commande exécutable de vérification** :
  - Édition locale : `bash scripts/verify.sh --quick` (ou test ciblé `cargo test -p <crate> --lib <module>` / `npx vitest run <fichier>`).
  - Fin de chantier / avant PR : `bash scripts/verify.sh --full`.

## Discipline de contexte et d'économie de quota
- **`/plan` ou `/plan /grill-me`** : avant toute modification complexe ou multi-crates.
- **`/btw <question>`** : pour les questions annexes en lecture seule sans polluer le fil principal.
- **`/rewind` (CLI) ou Revert (App)** : immédiatement en cas d'impasse plutôt que d'empiler les essais ratés.
- **`/compact <focus>`** : à chaque jalon franchi (fin d'exploration, fin d'un lot de tests).
- **`/clear`** : entre deux tâches sans lien.
- **`/context` et `/usage`** : pour surveiller la consommation tokens et quota.
- **Seuil critique de cache** : traiter **150k–250k tokens** comme zone d'alerte de dégradation du cache ; éviter de laisser dormir une longue session > 60 s avant une micro-question ; ajuster `AGY_CLI_AUTO_COMPACT_OVERRIDE` (ex. `180000`) si besoin.
- **Commandes coûteuses** : réserver `/boost`, `/swarm` et `/teamwork` aux cas qui le justifient réellement (fort impact quota).
- **Benchmark A/B recommandé** : comparer `/usage` avant et après sur 3 tâches comparables entre `Orchestrator (Neon) + Hydrogen`, `Hydrogen` direct et `Neon` direct.

## Migration des modèles (échéance 30 novembre 2026)
- Ne jamais utiliser `Argon`, `Gemini 3.8 Flash`, `GPT-OSS-120b` ni `Claude 4.6`.
- Utiliser Gemini 4 (`Neon`, `Hydrogen`, `Carbon`) ou `Claude Sonnet/Opus 5.5` (plan payant).
- Conformité ToS : passer uniquement par les voies officielles Antigravity (aucun proxy/wrapper OAuth tiers, risque 403 / suspension).
