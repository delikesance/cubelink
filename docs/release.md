# Release et mises à jour

## Flux de travail
1. Chaque sujet a sa branche, partie de **`canary`**, et une pull request vers `canary`. Le workflow `ci` tourne sur chaque PR, chaque push vers `canary` et `main` (c'est lui qui déclenche la pré-version et la release) et chaque nuit sur `main`. Son job `plan` (`scripts/ci-plan.mjs`, testé par `scripts/ci-plan.test.mjs`) ne lance que ce que la PR touche : front (lint, tsc, vitest), Rust (un job par système : clippy puis tests via cargo-nextest, scénarios X11 sous Xvfb, un à la fois), agent LAN sous Java 8 et 17, `cargo deny` (licences, sources, seulement quand les dépendances changent), E2E (Playwright simulé sous Windows, essai réel Linux ; PR seulement, non bloquants). Un fichier qu'aucune règle ne reconnaît (workflow, script) réveille tout. Les alertes RustSec tournent la nuit et quand les dépendances changent.
2. Un run vert dépose l'artefact `ci-verified-<arbre>` (30 jours). Après une fusion dans `canary`, si l'arbre obtenu a déjà été vérifié par la PR (la base n'a pas bougé entre-temps), les vérifications sont sautées ; sinon tout est vérifié. Puis `ci` appelle `canary.yml`, qui publie une **pré-version** (`v<x.y.z+1>-canary.<run>`) : **.msi** Windows, AppImage, paquet `.rpm` (Fedora) et paquet `.deb` (Ubuntu/Debian). Jamais « Latest », sans `latest.json` : les launchers installés ne la reçoivent pas. Les builds Windows et Linux tournent en parallèle et la pré-version n'est créée que si les deux réussissent.
3. Pour une release, le mainteneur fusionne `canary` dans **`main`** par une pull request. Le merge dans `main` déclenche `ci` ; l'arbre a normalement été vérifié par la PR `canary` → `main`, donc la release part aussitôt (sinon tout est vérifié d'abord). `ci` appelle `release.yml` : nouveau tag **`vMAJEUR.MINEUR.<n° de run ci>`**, build du **.msi** (Windows), de l'**AppImage** et du **.rpm** (Linux), signature des mises à jour, release GitHub avec `latest.json`. Si une vérification échoue, **rien n'est publié** : corriger, puis relancer les jobs échoués du run `ci` (la release part ensuite). Une doc seule (`docs/**`, `*.md`) ne lance ni `ci` ni release.
4. Caches Rust : un par système pour les vérifications (partagé avec les E2E, qui ne l'écrivent pas), écrit par `canary` et par le passage de nuit (branche par défaut, lisible par toutes les PR), plus un par système pour canary et pour la release. Le tout reste sous la limite de 10 Go du dépôt.

Majeur/mineur : champ `version` de `src-tauri/tauri.conf.json` (changer à la main pour 0.2, 1.0…). Le patch est le numéro de run du workflow `ci` (partagé avec les PR et canary : les patchs sautent des numéros mais restent uniques et croissants ; au premier passage sur ce schéma, vérifier que le patch dépasse celui de la dernière release, sinon l'updater ne propose rien, et qu'il reste ≤ 65535),
écrit dans `tauri.conf.json` seulement pendant le build (rien n'est commité). Lancement manuel : Actions → release → Run workflow construit tout sans jamais publier (pas d'option de publication : elle contournerait `ci` et son n° de run, plus petit, produirait un patch plus ancien que la dernière release). Seul `ci` publie, sur un push vers `main`.

## Mises à jour dans le launcher (`src-tauri/src/commands_update.rs`)
- Vérification ~10 s après le lancement puis toutes les 6 h, et bouton « Chercher une mise à jour » (Réglages → À propos).
- La mise à jour trouvée est seulement **proposée** (bannière « Télécharger » et Réglages → À propos) : rien n'est téléchargé sans clic de l'utilisateur (`update_download`). Une fois téléchargée, la bannière propose « Redémarrer et installer », refusé tant qu'une partie est en cours.
- Linux : l'AppImage est remplacée par renommage, donc seul son dossier doit être modifiable (elle tourne : l'ouvrir en écriture échouerait avec `ETXTBSY`).
- Source : `https://github.com/delikesance/cubelink/releases/latest/download/latest.json`, signature minisign vérifiée avec la clé publique de `tauri.conf.json`.
- Désactivé en mode test (`CUBELINK_TEST_MODE`).

## Secrets / variables GitHub
| Nom | Type | Rôle |
|---|---|---|
| `TAURI_SIGNING_PRIVATE_KEY` | secret (**obligatoire pour publier**, vérifié dès le job `version`) | clé privée de signature des mises à jour (`~/.tauri/cubelink-updater.key` en local ; **à sauvegarder**, la perdre casse les mises à jour des versions déjà installées) |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | secret (optionnel) | mot de passe de la clé (vide aujourd'hui) |
| `CUBELINK_CF_API_KEY` | secret (**obligatoire pour publier**) | clé de développeur CurseForge embarquée dans l'app (reconnaissance des mods au « Rejoindre », import et parcours CurseForge). Sans elle, la release refuse de publier |
| `CUBELINK_MS_CLIENT_ID` | secret (optionnel) | identifiant d'application Azure embarqué ; à défaut, la valeur par défaut de l'app |
| `MSIX_IDENTITY_NAME` | variable | Package/Identity/Name donné par le Partner Center (Microsoft Store). Sans les trois variables `MSIX_*`, le .msix porte l'identité Placeholder et ne sert qu'à tester |
| `MSIX_PUBLISHER` | variable | Package/Identity/Publisher du Partner Center (`CN=...`) |
| `MSIX_PUBLISHER_DISPLAY_NAME` | variable | nom d'éditeur affiché dans le Store |

Régénérer la clé : `npx tauri signer generate -w ~/.tauri/cubelink-updater.key`, puis mettre la clé publique dans `plugins.updater.pubkey`.
Les installations existantes ne pourront plus se mettre à jour automatiquement après un changement de clé.

Les secrets ne sont donnés qu'aux étapes `tauri build` (jamais dans l'environnement global d'un workflow), et `npm ci` tourne avec `--ignore-scripts` : un script d'installation npm ne peut pas lire la clé de signature.

## Outillage de la CI
- `rust-toolchain.toml` fixe la version de Rust, en local comme en CI. La monter à la main, dans une PR qui corrige les nouveaux lints de clippy.
- Les actions GitHub sont épinglées par SHA. `.github/dependabot.yml` ouvre chaque semaine des PR vers `canary` pour Cargo, npm et les actions.
- `deny.toml` règle `cargo deny` : licences permissives seulement, crates.io comme seule source, crates retirées refusées.
- `scripts/ci-apt.sh` installe les dépendances système Linux de Tauri sur les runners.

## Lien ami `cubelink://add/<code>`
- Le schéma est déclaré dans `tauri.conf.json` (`plugins.deep-link.desktop.schemes`) : le bundler l'écrit dans le MSI (registre) et dans le `.desktop` des .deb/.rpm/AppImage (`MimeType=x-scheme-handler/cubelink`). `scripts/rpm-smoke.sh` vérifie le `.desktop` du .rpm.
- MSIX : `uap:Protocol` dans `packaging/msix/AppxManifest.xml`. L'AppImage se réenregistre à chaque démarrage (`~/.local/share/applications/cubelink-handler.desktop`, `xdg-mime`) ; le MSI se réenregistre au démarrage s'il manque (clé du registre de l'utilisateur).
- Essai réel Linux (démarrage à froid avec le lien, second lancement transmis à l'instance ouverte) : `xvfb-run -a dbus-run-session -- node e2e/linux/friend-link-real.mjs`. Non vérifié en réel : clic depuis un navigateur, registre MSI, MSIX (le lien arrive-t-il en argument de ligne de commande), .rpm.
- Discord ne rend pas un schéma inconnu cliquable : le code `mcl2-…` reste le moyen principal de partage ; une page de redirection statique reste à faire.

## Limites connues
- MSI : installation « par machine » (demande les droits administrateur) ; l'ancien NSIS s'installait par utilisateur.
- Linux (.rpm) : construit en CI avec l'AppImage, puis installé par `dnf` dans un conteneur Fedora où le launcher doit tenir 20 s sous Xvfb (`scripts/rpm-smoke.sh`). Installation : `sudo dnf install ./Cubelink-<version>-1.x86_64.rpm`. Le launcher installé ainsi ne se met pas à jour seul : il signale la nouvelle version, on réinstalle le .rpm suivant.
- Pré-version canary, Windows : le .msi n'est pas signé (SmartScreen avertit) et il n'y a pas de .msix (réservé au Store, voir `release.yml`). WiX n'accepte pas le suffixe `-canary.N` : le ProductVersion du .msi est `x.y.z.<run>` (`bundle.windows.wix.version`, n° de run ≤ 65535) alors que l'app et le nom du fichier portent la version canary. Windows Installer ignore le 4e composant pour décider d'une mise à jour : un canary `x.y.z.13` n'en remplace pas un `x.y.z.12` (désinstaller d'abord) ; la vraie release suivante (`x.y.<run>`, patch plus grand) remplace normalement le canary. La CI installe le .msi en silencieux, vérifie le ProductVersion, le launcher et l'agent LAN, puis le désinstalle (`canary.yml`, job `windows`).
- Pré-version canary, Linux (.deb) : installation `sudo apt install ./Cubelink_<version>-canary.<run>_amd64.deb`. La version du paquet est `x.y.z` sans suffixe (Tauri exige du semver pur ; le suffixe n'est que dans le nom du fichier). La CI l'installe par `apt` dans un conteneur Ubuntu 22.04 où le launcher doit tenir 20 s sous Xvfb (`scripts/deb-smoke.sh`). Le .deb n'est pas encore joint aux vraies releases (`release.yml`).
- Les versions d'une pré-version sont calculées une fois par `scripts/canary-version.mjs` (testé par `scripts/canary-version.test.mjs`, lancé par le job `version`).
- Linux : l'AppImage est construite en CI ; non testée sur une vraie machine Linux (l'agent LAN, le lancement du jeu et la mise à jour y sont non éprouvés).
- Le .msi des releases GitHub n'est pas signé Authenticode : SmartScreen avertit. La voie sans alerte est le paquet MSIX du Store, que Microsoft signe ; il se téléverse à la main dans le Partner Center. Le .msix n'est **pas** joint à la release GitHub (non signé, il ne s'installe pas d'un double-clic) : on le récupère dans les artefacts du run `ci` (artefact `windows-msix`, conservé 90 jours par défaut par GitHub Actions), et il n'est valable que si les trois variables `MSIX_*` sont définies. Pour installer hors Store, prendre le .msi. Installé via le Store, le launcher coupe son updater interne.
