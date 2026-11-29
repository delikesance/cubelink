// Commande et environnement du jeu pour le banc : la vraie commande de Cubelink (première ligne du journal de l'instance),
// rendue jetable (profil hors ligne, dossier de jeu copié), et un environnement qui ne vise JAMAIS la session de l'utilisateur.

import fs from 'node:fs';

const DROPPED = ['--quickPlayMultiplayer', '--quickPlaySingleplayer', '--quickPlayPath', '--quickPlayRealms'];

/**
 * Découpe façon shell, comme `instance::split_args_shell(_, false)` côté Rust : espaces = séparateurs, `'...'` et `"..."`
 * littéraux, morceaux collés concaténés, `''` = argument vide.
 */
export function splitShell(s) {
  const out = [];
  let cur = '', has = false, quote = null;
  for (const c of s) {
    if (quote) { if (c === quote) quote = null; else cur += c; }
    else if (c === "'" || c === '"') { quote = c; has = true; }
    else if (/\s/.test(c)) { if (has) { out.push(cur); cur = ''; has = false; } }
    else { cur += c; has = true; }
  }
  if (quote) throw new Error('guillemet non fermé dans la ligne de commande');
  if (has) out.push(cur);
  return out;
}

/** Commande du jeu à partir du journal (`# <programme> <arguments>` en première ligne, voir core/src/command_line.rs). */
export function commandFromLog(log, { gameDir, world }) {
  const first = log.split('\n')[0];
  if (!first.startsWith('# ')) throw new Error('journal sans ligne de commande en tête');
  // Une commande d'enrobage d'instance (`env VAR=… mangohud java …`, voir wrap() dans launch_run.rs) précède Java : le banc
  // relance Java seul, ses propres réglages (GPU, MangoHud) ne doivent pas être écrasés.
  const words = splitShell(first.slice(2));
  const javaAt = words.findIndex((w) => /(^|\/)java(\.exe)?$/.test(w));
  if (javaAt < 0) throw new Error('aucun programme Java reconnaissable dans la ligne de commande du journal');
  const [program, ...raw] = words.slice(javaAt);
  const args = [];
  for (let i = 0; i < raw.length; i++) {
    if (raw[i].startsWith('-javaagent')) continue;
    if (DROPPED.includes(raw[i])) { i++; continue; }
    args.push(raw[i]);
  }
  const set = (key, value) => {
    const i = args.indexOf(key);
    if (i >= 0) args[i + 1] = value; else args.push(key, value);
  };
  set('--gameDir', gameDir);
  set('--username', 'Banc');
  set('--accessToken', '0');
  set('--userType', 'legacy');
  args.push('--quickPlaySingleplayer', world);
  return { program, args };
}

/** Mods actifs qui ralentissent le jeu sans focus (Dynamic FPS) : le jeu du banc n'a jamais le focus, ils fausseraient la mesure. */
export function focusLimiters(modFiles) {
  return modFiles.filter((f) => /^dynamic-?fps.*\.jar$/i.test(f));
}

/** Socket Wayland qui n'existe pas : libwayland y échoue au lieu de retomber sur `wayland-0` (la session de l'utilisateur). */
export const NO_WAYLAND = 'cubelink-banc-sans-wayland';

/** Pilote Vulkan (ICD) d'un GPU : le chargeur Vulkan ne charge que lui (`VK_DRIVER_FILES`), le jeu ne peut pas en choisir un autre. */
function icd(name) {
  for (const dir of ['/usr/share/vulkan/icd.d', '/etc/vulkan/icd.d']) {
    const p = `${dir}/${name}_icd.x86_64.json`;
    if (fs.existsSync(p)) return p;
  }
  return `/usr/share/vulkan/icd.d/${name}_icd.x86_64.json`;
}

const GPU_ENV = {
  auto: {},
  nvidia: { VK_DRIVER_FILES: icd('nvidia'), __NV_PRIME_RENDER_OFFLOAD: '1', __GLX_VENDOR_LIBRARY_NAME: 'nvidia' },
  intel: { VK_DRIVER_FILES: icd('intel') },
};

/**
 * Environnement du jeu. `mode` : `wayland` (le jeu vise `socket`, le compositeur du banc) ou `x11` (le jeu vise
 * `x11Display`, l'XWayland du banc). Dans les deux cas WAYLAND_DISPLAY et DISPLAY ont une valeur explicite.
 */
export function gameEnv(base, { mode, socket, x11Display, gpu }) {
  const gpuEnv = GPU_ENV[gpu];
  if (!gpuEnv) throw new Error(`GPU inconnu : ${gpu}`);
  if (mode === 'wayland') {
    return { ...base, ...gpuEnv, WAYLAND_DISPLAY: socket, SDL_VIDEODRIVER: 'wayland', DISPLAY: ':cubelink-banc-sans-x11' };
  }
  if (mode === 'x11') {
    if (!x11Display) throw new Error('mode x11 sans affichage XWayland');
    return { ...base, ...gpuEnv, WAYLAND_DISPLAY: NO_WAYLAND, SDL_VIDEODRIVER: 'x11', DISPLAY: x11Display };
  }
  throw new Error(`mode inconnu : ${mode}`);
}
