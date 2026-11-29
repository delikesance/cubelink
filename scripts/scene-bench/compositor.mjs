// Compositeurs du banc : un mutter (celui de GNOME) sans écran dans sa PROPRE session D-Bus, et au besoin un XWayland posé
// dessus. Rien n'est affiché sur le bureau de l'utilisateur ; chaque processus est arrêté par son groupe.
import fs from 'node:fs';
import path from 'node:path';
import { spawn } from 'node:child_process';

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function waitFor(check, ms, what) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (check()) return;
    await sleep(200);
  }
  throw new Error(`délai dépassé : ${what}`);
}

/** Arrête tout le groupe du processus (SIGTERM, puis SIGKILL au bout de 3 s). */
export async function stopGroup(proc) {
  if (!proc || proc.exitCode !== null) return;
  const signal = (s) => { try { process.kill(-proc.pid, s); } catch { /* déjà parti */ } };
  signal('SIGTERM');
  const end = Date.now() + 3000;
  while (proc.exitCode === null && proc.signalCode === null && Date.now() < end) await sleep(100);
  if (proc.exitCode === null && proc.signalCode === null) signal('SIGKILL');
}

function logStream(file) {
  return fs.openSync(file, 'a');
}

/** mutter --headless sur le socket `socket` (refusé s'il existe déjà), moniteur virtuel `width`x`height`@`refresh`. */
export async function startMutter({ runtimeDir, socket, width, height, refresh, workDir }) {
  const sockPath = path.join(runtimeDir, socket);
  if (fs.existsSync(sockPath)) throw new Error(`le socket ${sockPath} existe déjà : un autre banc tourne ?`);
  const log = logStream(path.join(workDir, 'mutter.log'));
  const script = 'exec mutter --headless --wayland --no-x11 --virtual-monitor "$0" --wayland-display "$1"';
  const proc = spawn('dbus-run-session', ['--', 'sh', '-c', script, `${width}x${height}@${refresh}`, socket], {
    env: { ...process.env, XDG_RUNTIME_DIR: runtimeDir, WAYLAND_DISPLAY: 'cubelink-banc-sans-wayland', DISPLAY: '' },
    stdio: ['ignore', log, log],
    detached: true,
  });
  await waitFor(() => fs.existsSync(sockPath) || proc.exitCode !== null, 15000, 'démarrage de mutter');
  if (proc.exitCode !== null) throw new Error(`mutter s'est arrêté (code ${proc.exitCode}), voir mutter.log`);
  return { proc, socket, stop: () => stopGroup(proc) };
}

/** Premier numéro d'affichage X libre à partir de 40. */
export function freeDisplay(exists = (p) => fs.existsSync(p)) {
  for (let n = 40; n < 100; n++) {
    if (!exists(`/tmp/.X11-unix/X${n}`) && !exists(`/tmp/.X${n}-lock`)) return `:${n}`;
  }
  throw new Error('aucun affichage X libre entre :40 et :99');
}

/** XWayland (une fenêtre racine `width`x`height`) sur le compositeur `socket`. */
export async function startXwayland({ runtimeDir, socket, width, height, workDir }) {
  const display = freeDisplay();
  const log = logStream(path.join(workDir, 'xwayland.log'));
  const proc = spawn('Xwayland', [display, '-geometry', `${width}x${height}`, '-noreset'], {
    env: { ...process.env, XDG_RUNTIME_DIR: runtimeDir, WAYLAND_DISPLAY: socket, DISPLAY: '' },
    stdio: ['ignore', log, log],
    detached: true,
  });
  await waitFor(() => fs.existsSync(`/tmp/.X11-unix/X${display.slice(1)}`) || proc.exitCode !== null, 10000, 'démarrage de XWayland');
  if (proc.exitCode !== null) throw new Error(`XWayland s'est arrêté (code ${proc.exitCode}), voir xwayland.log`);
  return { proc, display, stop: () => stopGroup(proc) };
}
