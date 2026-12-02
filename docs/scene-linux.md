# Scène Linux : banc de mesure et expériences (2026-11-29)

## Banc (`scripts/scene-bench/`)
`npm run bench:scene -- --instance <id> --world <monde> [--configs wayland,x11] [--gpu intel,nvidia] [--backend opengl|vulkan] [--runs N] [--refresh 60] [--out <fichier.md>]`

- Lance la **vraie commande** d'une instance (première ligne de `logs/<instance>/latest.log`), sur une copie jetable du dossier de
  jeu, avec un profil hors ligne, sans agent LAN, directement dans le monde demandé.
- Le jeu tourne dans un **mutter sans écran** (celui de GNOME) lancé dans sa propre session D-Bus. Le mode `x11` ajoute un XWayland posé
  sur ce mutter. **Rien ne s'affiche sur le bureau** : le jeu ne reçoit que le socket du banc. `WAYLAND_DISPLAY` n'est jamais retiré, car
  libwayland retomberait sur `wayland-0`, la session de l'utilisateur.
- GPU imposé par `VK_DRIVER_FILES` (Vulkan) et les variables PRIME de NVIDIA. Temps d'image enregistrés par MangoHud : couche implicite
  en Vulkan, `mangohud --dlsym` en OpenGL (Java charge libGL par dlopen).
- Synchro verticale active. Les options sont réécrites avant chaque passage : Minecraft les réécrit lui-même et change de rendu
  après un échec.

**Limite** : le moniteur virtuel de mutter sans écran plafonne la cadence (environ 45 images/s et un tiers d'images en retard à 60 Hz,
quels que soient le GPU et le mode). Le banc compare donc des configurations entre elles. La fluidité absolue se mesure dans une
vraie session.

## Mesures de référence (portable Intel UHD + RTX 4060, pilote NVIDIA 620.70, Mesa 26.2.6)
Instance `fabulously-optimized`, monde « Nouveau monde », rendu opengl, 1280x720 à 60 Hz, synchro verticale active, 30 s mesurées par passage.

| Passage | Rendu | Images/s | Moyenne (ms) | 99 % (ms) | 99,9 % (ms) | Images en retard |
|---|---|---|---|---|---|---|
| wayland-intel-1 | OpenGL, using drivers: 4.6 (Core Profile) Mesa 26.2.6 | 44.4 | 22.5 | 36.1 | 40.4 | 35.3 % |
| wayland-nvidia-1 | OpenGL, using drivers: 3.3.0 NVIDIA 620.70.06 | 44.5 | 22.5 | 44.3 | 48.5 | 32 % |
| wayland-intel-2 | OpenGL, using drivers: 4.6 (Core Profile) Mesa 26.2.6 | 44.6 | 22.4 | 41.9 | 52.7 | 33.3 % |
| wayland-nvidia-2 | OpenGL, using drivers: 3.3.0 NVIDIA 620.70.06 | 44.9 | 22.3 | 42.3 | 46.7 | 32.1 % |

Jeu seul, en Wayland, sans Scène : c'est la référence à laquelle comparer la Scène Wayland. Intel et RTX sont au même niveau : la
limite est la cadence de mutter sans écran, pas le GPU.

**Limites connues du banc**
- Mode `x11` (XWayland posé sur mutter sans écran) : OpenGL n'y est pas disponible (« Could not retrieve OpenGL functions »). Seul
  un rendu Vulkan y tourne, et les modpacks qui exigent OpenGL (Iris) y plantent.
- Les mods qui ralentissent un jeu sans focus (Dynamic FPS) sont désactivés sur la copie, puisque le jeu du banc n'a jamais le focus.
- Les journaux de Cubelink antérieurs à ce changement n'entourent pas de guillemets les arguments contenant des espaces : l'argument
  `-DFabricMcEmu` de Fabric y est coupé, et Minecraft démarre alors sans Fabric. Il faut relancer l'instance une fois avec ce Cubelink,
  ou passer `--log` avec une ligne corrigée.

## Expériences qui ont orienté le plan (hors dépôt)
- **Sous-surface accrochée à une fenêtre GTK 3** (comme Tauri), via la connexion Wayland de GTK et une file à nous, sous mutter
  sans écran avec entrées simulées par l'API RemoteDesktop : GTK reste fluide ; la souris au-dessus de la sous-surface ne va plus à
  GTK ; capture de souris accordée (`Locked`) avec mouvements relatifs ; touches avalées par un filtre GTK.
- **Une requête invalide** sur cette connexion partagée (`wl_surface.set_buffer_scale(0)`) fait quitter tout le launcher (GDK
  s'arrête sur erreur de protocole) : toute requête relayée doit être validée.
- **Minecraft 26** utilise SDL3 et passe en Wayland natif s'il le peut. Son rendu Vulkan reste bloqué en Wayland sur mutter sans
  écran (Intel comme NVIDIA), alors que son rendu OpenGL passe.
- **Reparentage X11 sous un gestionnaire de fenêtres** (XWM de weston) : la fenêtre du jeu est reprise par le gestionnaire et n'est plus
  affichée. C'est pour ça que la Scène X11 se replie sous GNOME.
- **gamescope** imbriqué n'a pas démarré correctement sur le banc : abandonné.
