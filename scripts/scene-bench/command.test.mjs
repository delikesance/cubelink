import { test } from 'node:test';
import assert from 'node:assert/strict';
import { commandFromLog, focusLimiters, gameEnv } from './command.mjs';

const LOG = '# /usr/lib/jvm/java-25/bin/java -Xmx4G -javaagent:/x/agent.jar -cp a.jar:b.jar net.minecraft.client.main.Main --username Moi --version 26.3 --gameDir /data/instances/p/minecraft --accessToken <masqué> --userType msa --quickPlayMultiplayer 127.0.0.1:1234\n[12:00:00] suite';

test('reprend la commande du journal, sans agent ni partie rapide, avec un profil hors ligne et un dossier de jeu jetable', () => {
  const c = commandFromLog(LOG, { gameDir: '/tmp/banc/jeu', world: 'Banc' });
  assert.equal(c.program, '/usr/lib/jvm/java-25/bin/java');
  assert.ok(!c.args.some((a) => a.startsWith('-javaagent')));
  assert.ok(!c.args.includes('--quickPlayMultiplayer'));
  const at = (k) => c.args[c.args.indexOf(k) + 1];
  assert.equal(at('--gameDir'), '/tmp/banc/jeu');
  assert.equal(at('--username'), 'Banc');
  assert.equal(at('--accessToken'), '0');
  assert.equal(at('--userType'), 'legacy');
  assert.equal(at('--quickPlaySingleplayer'), 'Banc');
});

test('arguments entre guillemets (journal de Cubelink récent) : relus à l\'identique', () => {
  const log = "# /usr/bin/java '-DFabricMcEmu= net.minecraft.client.main.Main ' net.fabricmc.loader.impl.launch.knot.KnotClient 'l'\"'\"'eau' '' --gameDir /g";
  const c = commandFromLog(log, { gameDir: '/tmp/j', world: 'W' });
  assert.equal(c.args[0], '-DFabricMcEmu= net.minecraft.client.main.Main ');
  assert.equal(c.args[1], 'net.fabricmc.loader.impl.launch.knot.KnotClient');
  assert.equal(c.args[2], "l'eau");
  assert.equal(c.args[3], '');
});

test('mods qui brident un jeu sans focus (le banc n\'a jamais le focus) : repérés, les autres non', () => {
  assert.deepEqual(focusLimiters(['dynamic-fps-3.11.jar', 'DynamicFPS-2.0.jar', 'sodium.jar', 'dynamic-fps-1.jar.disabled']), ['dynamic-fps-3.11.jar', 'DynamicFPS-2.0.jar']);
});

test('commande d\'enrobage (wrapper) : le banc relance Java seul, sans env ni mangohud ni variables imposées', () => {
  const log = '# env __NV_PRIME_RENDER_OFFLOAD=1 mangohud /jdk/bin/java -Xmx4G -cp a.jar Main --gameDir /g';
  const c = commandFromLog(log, { gameDir: '/tmp/j', world: 'W' });
  assert.equal(c.program, '/jdk/bin/java');
  assert.equal(c.args[0], '-Xmx4G');
});

test('ligne sans Java reconnaissable : erreur explicite', () => {
  assert.throws(() => commandFromLog('# gamemoderun ./lanceur --x', { gameDir: '/g', world: 'w' }), /Java/);
});

test('journal sans ligne de commande : erreur explicite', () => {
  assert.throws(() => commandFromLog('[12:00] rien', { gameDir: '/g', world: 'w' }), /ligne de commande/);
});

const base = { XDG_RUNTIME_DIR: '/run/user/1000', WAYLAND_DISPLAY: 'wayland-0', DISPLAY: ':0', HOME: '/home/x' };

test('Wayland : le jeu vise le socket du banc et jamais la session de l\'utilisateur', () => {
  const e = gameEnv(base, { mode: 'wayland', socket: 'cl-bench-1', gpu: 'auto' });
  assert.equal(e.WAYLAND_DISPLAY, 'cl-bench-1');
  assert.equal(e.SDL_VIDEODRIVER, 'wayland');
  assert.notEqual(e.DISPLAY, ':0');
});

test('X11 : WAYLAND_DISPLAY garde une valeur sans socket (sinon libwayland retombe sur wayland-0)', () => {
  const e = gameEnv(base, { mode: 'x11', socket: 'cl-bench-1', x11Display: ':42', gpu: 'nvidia' });
  assert.equal(e.DISPLAY, ':42');
  assert.equal(e.SDL_VIDEODRIVER, 'x11');
  assert.ok(e.WAYLAND_DISPLAY && e.WAYLAND_DISPLAY !== 'wayland-0' && e.WAYLAND_DISPLAY !== 'cl-bench-1');
  assert.match(e.VK_DRIVER_FILES, /nvidia_icd/);
});

test('Intel : seul le pilote Vulkan Intel est chargé', () => {
  const e = gameEnv(base, { mode: 'x11', socket: 's', x11Display: ':42', gpu: 'intel' });
  assert.match(e.VK_DRIVER_FILES, /intel_icd/);
  assert.doesNotMatch(e.VK_DRIVER_FILES, /nvidia/);
});

test('mode inconnu refusé', () => {
  assert.throws(() => gameEnv(base, { mode: 'autre', socket: 's', gpu: 'auto' }), /mode/);
});
