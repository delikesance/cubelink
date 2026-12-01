// Phase INVITE avec VRAI Minecraft (Fabric 26.3, JDK 25) : A (hote, vrai jeu + agent LAN) et B (invite, data-dir vide hormis
// versions/loaders/libraries copies). Amitie, join_start (transfert P2P des mods), join_play : B lance un vrai Minecraft en
// --quickPlayMultiplayer 127.0.0.1:<port du tunnel>. Profils HORS LIGNE : on rapporte ce que dit latest.log de B, sans
// contourner l'authentification du serveur LAN.   E2E_MC=1 npx playwright test -c e2e 15-real-guest --workers=1
import fs from 'node:fs';
import path from 'node:path';
import { test, expect, invoke } from './harness/fixtures';
import { AGENT_JAR, findJava25, killProcsOfDir, prepareDataDir, readLog, sleep, startRealApp, tmpRoot, type RealApp } from './helpers/e2e14-real';
import { hostThenTransfer, javaCmd, stallDiag } from './helpers/e2e15-guest';

test.skip(process.env.E2E_MC !== '1', 'Reserve a E2E_MC=1 : vrai Minecraft, Internet, JDK 25.');

const ID = 'fabulously-optimized';

async function boot(binary: string, root: string, name: string, instanceId: string | null, env: Record<string, string>) {
  const dataDir = path.join(root, 'data-' + name);
  fs.mkdirSync(path.join(root, name), { recursive: true });
  prepareDataDir(dataDir, instanceId);
  const app = await startRealApp(binary, path.join(root, name), dataDir, { CUBELINK_JAVA_PATH: findJava25(), ...env });
  await app.page.waitForSelector('main[data-route="login"]', { timeout: 30_000 });
  await invoke(app.page, 'auth_offline_login', { name });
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
    a = await boot(binary, root, 'Hote', ID, { CUBELINK_LAN_AGENT: AGENT_JAR, CUBELINK_LAN_NOAUTH: '1', CUBELINK_QUICKPLAY_WORLD: 'Nouveau monde', CUBELINK_LAN_NOAUTH: '1' /* TEST uniquement : serveur LAN sans verification de session (l'invite de test est hors ligne) */ });
    b = await boot(binary, root, 'Invite', null, {});
    const A = a;
    const B = b;
    const { guest } = await hostThenTransfer(A, B, ID);
    const okRe = /Invite.*(logged in|joined the game)/;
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
    expect(readLog(A.dataDir, ID)).toMatch(/TEST authentification serveur DESACTIVEE/);
    expect(verdict, 'l\'invite doit entrer dans le monde de A').toBe('ENTRE dans le monde');
    expect(verdict, "l'invite doit entrer dans le monde de l'hote").toBe('ENTRE dans le monde');
    expect(readLog(A.dataDir, ID)).toMatch(/TEST authentification serveur DESACTIVEE/);
  } finally {
    await a?.close();
    await b?.close();
    killProcsOfDir(root);
    fs.rmSync(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 });
  }
});
