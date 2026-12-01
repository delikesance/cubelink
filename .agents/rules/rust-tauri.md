---
trigger: glob
globs: "*.rs, Cargo.toml, Cargo.lock, deny.toml"
description: "Conventions Rust et Tauri 2 pour les crates core, p2p, host et src-tauri de Cubelink."
---

# Conventions Rust & Tauri 2 (Cubelink)

## Frontières des crates
- `cubelink-core` (`core/`) : logique métier Minecraft, auth, loaders, Hearth serveur, mrpack.
- `cubelink-p2p` (`p2p/`) : protocole amis Iroh/QUIC, baux Hearth, transferts, crypto identité.
- `cubelink-host` (`host/`) : intégration Scène Windows Win32 / Linux X11 (`opt-level = 3` en dev).
- `cubelink` (`src-tauri/`) : commandes/événements Tauri 2 et bindings Specta.

## Règles de qualité et de contrat
- Toute commande ou événement Tauri ajouté/modifié dans `src-tauri/` exige la mise à jour dans le même commit de `src/services/bindings.ts` (`npm run bindings`), `src/services/fake.ts` et `docs/contrats.md`.
- Zéro warning toléré : `cargo fmt --all --check` et `cargo clippy --workspace --all-targets -- -D warnings` doivent passer.
- Gestion d'erreurs typée via `thiserror` / `anyhow` ; pas de `unwrap()` en chemin de production.
- Cryptographie et secrets : respecter `argon2` + `chacha20poly1305` + `ed25519-dalek` + `zeroize` sans journaliser de tokens ou clés.
- Lancer d'abord les tests ciblés (`cargo test -p <crate> --lib <module>`), puis `bash scripts/verify.sh --quick` ou `--full`.
