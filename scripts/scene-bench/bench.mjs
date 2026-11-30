// Banc de fluidité de la Scène Linux. Lance la VRAIE commande d'une instance Cubelink (copie jetable, profil hors ligne)
// dans un mutter sans écran, synchronisation verticale active, et mesure les temps d'image avec MangoHud (couche Vulkan).
// Rien ne s'affiche sur le bureau : le jeu ne vise que le compositeur du banc (voir command.mjs, gameEnv).
//
//   node scripts/scene-bench/bench.mjs --instance <id> --world <monde> [--configs wayland,x11] [--gpu intel,nvidia]
//        [--runs 2] [--refresh 60] [--backend opengl|vulkan] [--log <latest.log>] [--out docs/rapports/scene-linux-mesures.md]
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { parseArgs } from 'node:util';
import { commandFromLog, focusLimiters, gameEnv } from './command.mjs';
import { frameStats, parseMangoHudCsv } from './stats.mjs';
import { spawnGroup, startMutter, startXwayland, stopGroup } from './compositor.mjs';

/** Groupes en cours : arrêtés en fin de banc, sur erreur ou sur Ctrl-C (tous sont détachés, Node seul ne les emporterait pas). */
const live = new Set();
async function stopAll() {
  for (const p of [...live].reverse()) await stopGroup(p);
  live.clear();
}
/** Copie jetable du jeu en cours (plusieurs Go) : supprimée à la fin, sur erreur comme sur Ctrl-C. */
let gameCopy = null;
const dropCopy = () => { if (gameCopy) fs.rmSync(gameCopy, { recursive: true, force: true }); };
for (const sig of ['SIGINT', 'SIGTERM']) {
  process.on(sig, () => { stopAll().finally(() => { dropCopy(); process.exit(130); }); });
}

const WIDTH = 1280, HEIGHT = 720, LOG_DELAY_S = 45, LOG_SECONDS = 30;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

const { values: opt } = parseArgs({
  options: {
    instance: { type: 'string' }, world: { type: 'string' }, configs: { type: 'string', default: 'wayland,x11' },
    gpu: { type: 'string', default: 'auto' }, backend: { type: 'string', default: 'opengl' }, runs: { type: 'string', default: '2' }, refresh: { type: 'string', default: '60' },
    out: { type: 'string' }, log: { type: 'string' }, data: { type: 'string', default: path.join(os.homedir(), '.local/share/app.cubelink.launcher') },
  },
});
if (!opt.instance || !opt.world) {
  console.error('usage : bench.mjs --instance <id> --world <monde> [--configs wayland,x11] [--gpu auto|intel|nvidia,...] [--runs N]');
  process.exit(2);
}
const runtimeDir = process.env.XDG_RUNTIME_DIR;
if (!runtimeDir) throw new Error('XDG_RUNTIME_DIR absent');
const refresh = Number(opt.refresh);

/** Options du passage, réécrites AVANT chaque passage : Minecraft les réécrit lui-même (et change de rendu après un échec). */
function writeOptions(game) {
  const optionsFile = path.join(game, 'options.txt');
  const keep = (fs.existsSync(optionsFile) ? fs.readFileSync(optionsFile, 'utf8') : '')
    .split('\n').filter((l) => l && !/^(enableVsync|maxFps|preferredGraphicsBackend|fullscreen):/.test(l));
  const backend = opt.backend === 'vulkan' ? 'vulkan' : 'opengl';
  fs.writeFileSync(optionsFile, [...keep, 'enableVsync:true', 'maxFps:260', `preferredGraphicsBackend:"${backend}"`, 'fullscreen:false'].join('\n') + '\n');
}

/** Copie jetable du dossier de jeu. */
function prepareGame(work) {
  const src = path.join(opt.data, 'instances', opt.instance, 'minecraft');
  const game = path.join(work, 'jeu');
  fs.cpSync(src, game, { recursive: true });
  if (!fs.existsSync(path.join(game, 'saves', opt.world))) {
    const worlds = fs.existsSync(path.join(game, 'saves')) ? fs.readdirSync(path.join(game, 'saves')) : [];
    throw new Error(`monde « ${opt.world} » absent ; mondes disponibles : ${worlds.join(', ') || 'aucun'}`);
  }
  const mods = path.join(game, 'mods');
  for (const f of fs.existsSync(mods) ? focusLimiters(fs.readdirSync(mods)) : []) {
    fs.renameSync(path.join(mods, f), path.join(mods, f + '.disabled'));
    console.log(`mod désactivé sur la copie (bride le jeu sans focus) : ${f}`);
  }
  return game;
}

/** Un passage : lance le jeu, attend le journal MangoHud, arrête le jeu, rend les statistiques. */
async function runOnce({ label, env, command, work, game: gameDir }) {
  writeOptions(gameDir);
  const dir = path.join(work, label);
  fs.mkdirSync(dir, { recursive: true });
  const out = fs.openSync(path.join(dir, 'jeu.log'), 'a');
  const mango = `output_folder=${dir},autostart_log=${LOG_DELAY_S},log_duration=${LOG_SECONDS},log_interval=0,fps,frametime`;
  // Vulkan : couche implicite MangoHud (MANGOHUD=1). OpenGL : Java charge libGL par dlopen, d'où `mangohud --dlsym`.
  const gameArgs = [...command.args, '--width', String(WIDTH), '--height', String(HEIGHT)];
  const [program, args] = opt.backend === 'vulkan' ? [command.program, gameArgs] : ['mangohud', ['--dlsym', command.program, ...gameArgs]];
  const game = spawnGroup(program, args, {
    env: { ...env, MANGOHUD: '1', MANGOHUD_CONFIG: mango }, stdio: ['ignore', out, out], cwd: gameDir,
  });
  live.add(game);
  const csvOf = () => fs.readdirSync(dir).find((f) => f.endsWith('.csv') && !f.includes('summary'));
  const end = Date.now() + (LOG_DELAY_S + LOG_SECONDS + 60) * 1000;
  while (Date.now() < end && game.exitCode === null && !fs.readdirSync(dir).some((f) => f.includes('summary'))) await sleep(1000);
  await stopGroup(game);
  live.delete(game);
  if (game.startError) return { label, driver: '?', error: `lancement impossible : ${game.startError.message}` };
  const log = fs.readFileSync(path.join(dir, 'jeu.log'), 'utf8');
  const driver = (log.match(/Using graphics backend [^\n]+/) || ['?'])[0].replace('Using graphics backend ', '');
  if (!log.includes('logged in with entity id')) return { label, driver, error: 'le monde ne s\'est pas chargé' };
  const crash = (log.match(/IllegalStateException: [^\n]+/) || [])[0];
  const csv = csvOf();
  if (!csv) return { label, driver, error: crash || 'aucun journal MangoHud' };
  return { label, driver, ...frameStats(parseMangoHudCsv(fs.readFileSync(path.join(dir, csv), 'utf8')), refresh) };
}

function report(results) {
  const rows = results.map((r) => r.error
    ? `| ${r.label} | ${r.driver} | échec : ${r.error} | | | | |`
    : `| ${r.label} | ${r.driver} | ${r.fps} | ${r.meanMs} | ${r.p99Ms} | ${r.p999Ms} | ${r.latePct} % |`);
  return [
    `Instance \`${opt.instance}\`, monde « ${opt.world} », rendu ${opt.backend}, ${WIDTH}x${HEIGHT} à ${refresh} Hz, synchro verticale active, ${LOG_SECONDS} s mesurées par passage.`,
    '',
    '| Passage | Rendu | Images/s | Moyenne (ms) | 99 % (ms) | 99,9 % (ms) | Images en retard |',
    '|---|---|---|---|---|---|---|',
    ...rows,
  ].join('\n');
}

async function main() {
  const work = fs.mkdtempSync(path.join(os.tmpdir(), 'cubelink-banc-'));
  const results = [];
  try {
    // Journal d'un Cubelink récent : la ligne de commande met entre guillemets les arguments à espaces (core/src/command_line.rs).
    const logFile = opt.log ?? path.join(opt.data, 'logs', opt.instance, 'latest.log');
    gameCopy = path.join(work, 'jeu');
    const gameDir = prepareGame(work);
    const command = commandFromLog(fs.readFileSync(logFile, 'utf8'), { gameDir, world: opt.world });
    const socket = `cubelink-banc-${process.pid}`;
    const mutter = await startMutter({ runtimeDir, socket, width: WIDTH, height: HEIGHT, refresh, workDir: work });
    live.add(mutter.proc);
    const xw = opt.configs.includes('x11') ? await startXwayland({ runtimeDir, socket, width: WIDTH, height: HEIGHT, workDir: work }) : null;
    if (xw) live.add(xw.proc);
    for (let run = 1; run <= Number(opt.runs); run++) {
      for (const gpu of opt.gpu.split(',')) {
        for (const mode of opt.configs.split(',')) {
          const label = `${mode}-${gpu}-${run}`;
          const env = gameEnv(process.env, { mode, socket, x11Display: xw?.display, gpu });
          const r = await runOnce({ label, env, command, work, game: gameDir });
          console.log(JSON.stringify(r));
          results.push(r);
        }
      }
    }
  } finally {
    await stopAll();
    // La copie de l'instance pèse plusieurs Go : supprimée dans tous les cas (les journaux de passage restent).
    dropCopy();
  }
  const md = report(results);
  console.log('\n' + md);
  if (opt.out) fs.writeFileSync(opt.out, md + '\n');
}

main().catch((e) => { console.error(`banc : ${e.message}`); process.exit(1); });
