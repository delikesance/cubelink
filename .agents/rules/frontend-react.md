---
trigger: glob
globs: "*.ts, *.tsx, *.css, index.html, vite.config.ts, tsconfig.json, package.json"
description: "Conventions React 19, TypeScript strict, Vite 8 et Vitest pour le frontend Cubelink."
---

# Conventions Frontend React / TypeScript (Cubelink)

- **TypeScript strict** : zéro `any` implicite ou injustifié ; `npx tsc --noEmit` doit toujours passer.
- **Bindings Specta** : consommer `src/services/bindings.ts` sans jamais le modifier à la main (régénérer via `npm run bindings`). Maintenir la parité avec `src/services/fake.ts` pour les tests et le mode mock.
- **UX & Modularité** : respecter `docs/ux-guidelines.md`. Garder les composants UI et hooks ciblés et modulaires (< 200–400 lignes pour les nouveaux fichiers).
- **Tests & Vérification** : couvrir les comportements critiques avec Vitest (`npx vitest run <fichier>`) et Playwright (`npm run e2e` si pertinent), puis valider avec `npx tsc --noEmit && npx vitest run` (ou `bash scripts/verify.sh --quick`).
