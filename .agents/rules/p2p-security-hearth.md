---
trigger: model_decision
description: "Appliquer lors de toute modification touchant au P2P (Iroh/QUIC), à Hearth (serveur partagé/baux), à l'authentification Microsoft/Minecraft ou à la Scène (host Win32/X11)."
---

# Invariants Sécurité P2P, Hearth, Auth & Scène

## P2P & Transferts (`p2p/`)
- Vérifier l'authentification mutuelle des pairs et la validité des permissions par ami avant tout flux ou transfert.
- Empêcher toute traversée de chemin (`..`, liens symboliques hors racine d'instance) lors de la réception/extraction de fichiers.

## Hearth (`core/src/hearth/`, `p2p/src/hearth/`, `src-tauri/src/hearth.rs`)
- Préserver la cohérence de la machine à états des baux (`lease.rs`), de l'outbox (`outbox.rs`) et de la synchronisation (`sync.rs`, `version.rs`).
- Protéger les sauvegardes d'identité `.cubelink-id` (`identity_backup.rs`) et ne jamais exposer de secret/token dans les logs `tracing`.

## Authentification (`core/src/auth/`)
- Ne jamais journaliser ni exposer de jetons Microsoft/Xbox/Minecraft en clair.

## La Scène (`host/`)
- Aucun test réel `host/tests/` ni `E2E_REAL*` sans demande explicite de l'utilisateur (ouvrent des fenêtres/jeu).
- Aucune saisie souris/clavier réelle ni vol de focus sur le bureau de l'utilisateur.
