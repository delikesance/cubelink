// Phase INVITE avec VRAI COMPTE MICROSOFT (autorise par l'utilisateur) : A = hote hors ligne, serveur LAN en mode NORMAL (aucun levier noauth) ;
// B = invite avec la session reelle copiee dans un dossier temporaire (supprime a la fin ; jetons jamais affiches).
//   E2E_MC=1 E2E_REAL_ACCOUNT=1 npx playwright test -c e2e 16-real-guest-account --workers=1
import fs from 'node:fs';
import path from 'node:path';
import { test, expect, invoke } from './harness/fixtures';
import { AGENT_JAR, findJava25, killProcsOfDir, prepareDataDir, readLog, sleep, startRealApp, tmpRoot, type RealApp } from './helpers/e2e14-real';
import { hostThenTransfer, javaCmd, stallDiag } from './helpers/e2e15-guest';

test.skip(process.env.E2E_MC !== '1' || process.env.E2E_REAL_ACCOUNT !== '1', 'Reserve a E2E_MC=1 E2E_REAL_ACCOUNT=1 : vrai Minecraft, vrai compte Microsoft, Internet, JDK 25.');
const REAL_AUTH = path.join(process.env.APPDATA ?? '', 'app.cubelink.launcher', 'auth');

const ID = 'fabulously-optimized';

let realName = '';

async function boot(binary: string, root: string, name: string, instanceId: string | null, env: Record<string, string>, realAuth = false) {
  const dataDir = path.join(root, 'data-' + name);
  fs.mkdirSync(path.join(root, name), { recursive: true });
  prepareDataDir(dataDir, instanceId);
  if (realAuth) fs.cpSync(REAL_AUTH, path.join(dataDir, 'auth'), { recursive: true });
  const app = await startRealApp(binary, path.join(root, name), dataDir, { CUBELINK_JAVA_PATH: findJava25(), ...env });
  if (realAuth) {
    await app.page.waitForSelector('main[data-route]', { timeout: 30_000 });
    const who = await invoke<{ name?: string; username?: string } | null>(app.page, 'auth_status');
    if (!who) throw new Error('session reelle absente chez B (auth_status = null)');
    realName = who.name ?? who.username ?? '';
    console.log('[mc3] invite : session reelle chargee (pseudo ' + realName + ')');
  } else {
    await app.page.waitForSelector('main[data-route="login"]', { timeout: 30_000 });
    await invoke(app.page, 'auth_offline_login', { name });
  }
  const s = await invoke<Record<string, unknown>>(app.page, 'settings_get');
  await invoke(app.page, 'settings_set', { settings: { ...s, close_on_launch: false } });
  return app;
}

test('invite reel : amitie, transfert P2P des mods, join_play avec vrai Minecraft', async ({ binary }) => {
  test.setTimeout(1_500_000);
  const root = tmpRoot('cubelink-mc2-');
  let a: RealApp | undefined;
  let b: RealApp | undefined;
  try {
    a = await boot(binary, root, 'Hote', ID, { CUBELINK_LAN_AGENT: AGENT_JAR, CUBELINK_QUICKPLAY_WORLD: 'Nouveau monde' });
    b = await boot(binary, root, 'Invite', null, {}, true);
    const A = a;
    const B = b;
    const { guest } = await hostThenTransfer(A, B, ID);
    const okRe = new RegExp(realName.replace(/[^A-Za-z0-9_]/g, '.') + '.*(logged in|joined the game)');
    const koRe = /Invalid session|Failed to verify username|Lost connection|Disconnecting|multiplayer\.disconnect|Failed to connect|Couldn't connect|Connection refused|Connection reset/i;
    const end = Date.now() + 420_000;
    let verdict = 'delai depasse';
    let stallSince: number | undefined;
    let stallDumped = false;
    while (Date.now() < end) {
      if (okRe.test(readLog(A.dataDir, ID))) { verdict = 'ENTRE dans le monde'; break; }
      if (koRe.test(readLog(B.dataDir, guest!.id))) { await sleep(5000); verdict = okRe.test(readLog(A.dataDir, ID)) ? 'ENTRE dans le monde' : 'REFUSE/DECONNECTE'; break; }
      if (B.proc.exitCode !== null) { verdict = 'app B arretee'; break; }
      if (!stallDumped && /Overlay is removed/.test(readLog(B.dataDir, guest!.id)) && !/Connecting to/.test(readLog(B.dataDir, guest!.id))) {
        stallSince ??= Date.now();
        if (Date.now() - stallSince > 60_000) { stallDumped = true; console.log('[mc2] DIAGNOSTIC quickPlay bloque depuis 60 s :\n' + stallDiag(root + path.sep + 'data-Invite')); }
      }
      await sleep(2000);
    }
    console.log('[mc2] verdict invite : ' + verdict);
    console.log('[mc2] sortie launcher B (filtree) : ' + B.log.join('').split(/\r?\n/).filter((l) => /tunnel|quickPlay|erreur|error|launch|premier plan/i.test(l)).slice(-15).join(' | '));
    console.log('[mc2] ligne de commande java de B : ' + (javaCmd(root + path.sep + 'data-Invite').match(/--quickPlayMultiplayer\s+\S+/) ?? ['(absent)'])[0]);
    const tail = (s: string) => s.split(/\r?\n/).slice(-25).join('\n');
    console.log('[mc2] fin de latest.log de B :\n' + tail(readLog(B.dataDir, guest!.id)));
    console.log('[mc2] fin de latest.log de A :\n' + tail(readLog(A.dataDir, ID)));
    const sel = (s: string) => s.split(/\r?\n/).filter((l) => /quickPlay|Setting user|Invalid session|Disconnect|Connecting to|Failed to|Authentication|multiplayer\.|Lost connection|joined the game|logged in|Online mode|verify/i.test(l)).join('\n');
    console.log('[mc2] latest.log de B :\n' + sel(readLog(B.dataDir, guest!.id)));
    console.log('[mc2] latest.log de A :\n' + sel(readLog(A.dataDir, ID)));
    expect(readLog(A.dataDir, ID), "aucun levier noauth dans ce test").not.toMatch(/DESACTIVEE/);
    expect(verdict, "le vrai compte doit entrer dans le monde de A (serveur LAN en mode normal)").toBe("ENTRE dans le monde");
  } finally {
    await a?.close();
    await b?.close();
    // Si Microsoft a renouvele la session pendant le test, on rapporte la plus recente chez l'utilisateur (sinon son Cubelink installe garderait un jeton perime).
    try {
      const mine = path.join(root, 'data-Invite', 'auth', 'tokens.bin');
      const orig = path.join(REAL_AUTH, 'tokens.bin');
      if (fs.existsSync(mine) && fs.existsSync(orig) && !fs.readFileSync(mine).equals(fs.readFileSync(orig))) {
        fs.copyFileSync(mine, orig);
        console.log('[mc3] session renouvelee : copiee vers le Cubelink installe');
      }
    } catch (e) { console.log('[mc3] copie de session impossible : ' + String(e).slice(0, 120)); }
    killProcsOfDir(root);
    // Le dossier contient une copie de la session reelle : il DOIT disparaitre, mais un echec de nettoyage ne doit pas masquer l'erreur du test.
    try { fs.rmSync(path.join(root, 'data-Invite', 'auth'), { recursive: true, force: true }); } catch { /* repris ci-dessous */ }
    try { fs.rmSync(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 }); } catch (e) { console.log('[mc3] nettoyage incomplet : ' + String(e).slice(0, 120)); }
  }
});
