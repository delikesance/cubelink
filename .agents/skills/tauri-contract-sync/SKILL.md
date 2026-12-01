---
name: tauri-contract-sync
description: "Synchronise les commandes et événements Tauri 2 entre Rust (src-tauri), les bindings TypeScript Specta (src/services/bindings.ts), les doublures de test (src/services/fake.ts) et la documentation contractuelle (docs/contrats.md)."
---

# Synchronisation des Contrats Tauri 2

Utiliser cette skill dès qu'une commande `#[tauri::command]`, un type Specta partagé ou un événement Tauri est ajouté, modifié ou supprimé.

## Étapes
1. Mettre à jour la commande ou l'événement Rust dans `src-tauri/` (et les types associés dans `core/` ou `p2p/`).
2. Régénérer les bindings TypeScript :
   ```bash
   npm run bindings
   ```
3. Mettre à jour les doublures de test / mode mock dans `src/services/fake.ts` et les appels UI dans `src/`.
4. Documenter la signature, les erreurs et la sémantique dans `docs/contrats.md` dans le même commit.
5. Vérifier la cohérence bout-en-bout :
   ```bash
   bash scripts/verify.sh --quick
   ```
