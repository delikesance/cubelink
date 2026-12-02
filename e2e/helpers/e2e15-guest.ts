// Étapes communes aux scénarios invité réels (15 et 16) : diagnostic du java bloqué, ping de statut, hôte -> amitié -> transfert -> join_play.
import fs from 'node:fs';
import net from 'node:net';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { expect, invoke, inviteAllFriends, joinStart, testState } from '../harness/fixtures';
import { findJava25, waitLog, type RealApp } from './e2e14-real';
import { makeFriends, friendKeyOnB, guestInstance, recordEvents, waitProgress, lastProgress } from './e2e2-common';

/** Etat du java de l'invite quand le quickPlay ne part pas : pile du Render thread (jcmd), fenetre reduite/au premier plan. Lecture seule. */
export function stallDiag(dirNeedle: string): string {
  const out: string[] = [];
  try {
    const pids = execFileSync('powershell', ['-NoProfile', '-Command', `Get-CimInstance Win32_Process -Filter "Name='java.exe'" | Where-Object { $_.CommandLine -like '*${dirNeedle.replace(/'/g, "''")}*' } | ForEach-Object { $_.ProcessId }`], { encoding: 'utf8', timeout: 30_000 }).split(/\s+/).filter(Boolean);
    for (const pid of pids) {
      try {
        const dump = execFileSync(path.join(path.dirname(findJava25()), 'jcmd.exe'), [pid, 'Thread.print'], { encoding: 'utf8', timeout: 30_000, maxBuffer: 20_000_000 });
        const i = dump.indexOf('"Render thread"');
        out.push(`pid ${pid} Render thread :\n` + (i >= 0 ? dump.slice(i, i + 3000).split(/\r?\n\r?\n/)[0] : '(introuvable)'));
      } catch (e) { out.push(`pid ${pid} jcmd echec : ${String(e).slice(0, 200)}`); }
    }
    out.push(execFileSync('powershell', ['-NoProfile', '-Command', `Add-Type 'using System;using System.Runtime.InteropServices;public class W{[DllImport("user32.dll")]public static extern bool IsIconic(IntPtr h);[DllImport("user32.dll")]public static extern IntPtr GetForegroundWindow();}'; Get-Process java | Where-Object { $_.MainWindowHandle -ne 0 } | ForEach-Object { "fenetre '" + $_.MainWindowTitle + "' pid " + $_.Id + " reduite=" + [W]::IsIconic($_.MainWindowHandle) + " premier-plan=" + ([W]::GetForegroundWindow() -eq $_.MainWindowHandle) }`], { encoding: 'utf8', timeout: 30_000 }));
  } catch (e) { out.push('diagnostic impossible : ' + String(e).slice(0, 200)); }
  return out.join('\n');
}

export function javaCmd(needle: string): string {
  try {
    return execFileSync('powershell', ['-NoProfile', '-Command', `Get-CimInstance Win32_Process -Filter "Name='java.exe'" | Where-Object { $_.CommandLine -like '*${needle.replace(/'/g, "''")}*' } | ForEach-Object { $_.CommandLine }`], { encoding: 'utf8', timeout: 30_000 });
  } catch { return ''; }
}

/** Ping de statut Minecraft (handshake + status request) a travers le tunnel : prouve que le tunnel atteint le serveur de A. */
function statusPing(port: number): Promise<string> {
  const varint = (n: number) => { const b: number[] = []; do { let x = n & 0x7f; n >>>= 7; if (n) x |= 0x80; b.push(x); } while (n); return Buffer.from(b); };
  const pkt = (body: Buffer) => Buffer.concat([varint(body.length), body]);
  return new Promise((resolve, reject) => {
    const s = net.connect(port, '127.0.0.1');
    const host = Buffer.from('127.0.0.1');
    const hs = Buffer.concat([varint(0), varint(767), varint(host.length), host, Buffer.from([port >> 8, port & 255]), varint(1)]);
    s.on('connect', () => { s.write(pkt(hs)); s.write(pkt(varint(0))); });
    let buf = Buffer.alloc(0);
    s.on('data', (d) => {
      buf = Buffer.concat([buf, d]);
      const t = buf.toString('utf8');
      const i = t.indexOf('{"');
      if (i >= 0 && t.includes('"version"')) { s.destroy(); resolve(t.slice(i, i + 300)); }
    });
    s.setTimeout(30_000, () => { s.destroy(); reject(new Error('pas de reponse en 30 s (octets recus : ' + buf.length + ')')); });
    s.on('error', reject);
  });
}

/** Lance l'instance de A, attend son monde LAN, puis amitié, transfert P2P des mods vers B, ping via tunnel et join_play de B. */
export async function hostThenTransfer(A: RealApp, B: RealApp, id: string): Promise<{ keyA: string; guest: NonNullable<Awaited<ReturnType<typeof guestInstance>>> }> {
  await invoke(A.page, 'instances_launch', { id });
  await waitLog(A.dataDir, id, /Published LAN server on port|Started serving on|Local game hosted on port/, 600_000, () => (A.proc.exitCode !== null ? 'app A arretee' : null));
  await expect.poll(async () => (await invoke<{ world_port: number | null }>(A.page, 'host_state')).world_port, { timeout: 60_000 }).toBeGreaterThan(1023);
  console.log('[mc2] hote : ' + JSON.stringify(await invoke(A.page, 'host_state')));

  await makeFriends(A as any, B as any);
  await inviteAllFriends(A as any); // règle de jonction : B est invité pour cette partie
  const keyA = await friendKeyOnB(B as any);
  await recordEvents(B.page, 'transfer://progress');
  const plan = await invoke<{ to_receive: number; manifest: { files: unknown[] } }>(B.page, 'join_plan', { friend_public_key: keyA });
  console.log(`[mc2] plan : ${plan.manifest.files.length} fichiers, ${plan.to_receive} a recevoir`);
  await joinStart(B.page, keyA);
  await waitProgress(B.page, (p) => p.phase === 'done' || p.phase === 'failed', 900_000, 'fin du transfert');
  const last = await lastProgress(B.page);
  console.log('[mc2] fin du transfert : ' + JSON.stringify(last));
  expect(last.phase, last.error).toBe('done');
  const guest = await guestInstance(B as any);
  expect(guest).not.toBeNull();
  const modsDir = path.join(guest!.gameDir, 'mods');
  console.log(`[mc2] mods installes chez B : ${fs.existsSync(modsDir) ? fs.readdirSync(modsDir).length : 0}`);

  // Preuve du tunnel : ping de statut Minecraft a travers un tunnel ouvert vers A.
  const tp = await invoke<number>(B.page, 'join_open_tunnel', { friend_public_key: keyA });
  try { console.log(`[mc2] ping de statut via tunnel ${tp} : ` + await statusPing(tp)); }
  catch (e) { console.log('[mc2] ping de statut echec : ' + String(e)); }
  await invoke(B.page, 'join_close_tunnel');

  await invoke(B.page, 'join_play', { friend_public_key: keyA, instance_id: guest!.id });
  console.log('[mc2] join_play : tunnel invite sur 127.0.0.1:' + (await testState(B.page)).guest_tunnel_port);
  return { keyA, guest: guest! };
}
