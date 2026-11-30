// Gel / degel d'un processus Windows (NtSuspendProcess) pour les E2E.
// Un petit executable est compile une seule fois (csc du .NET Framework) : un appel prend quelques ms,
// contre 1 a 2 s pour PowerShell + Add-Type, le temps qu'un transfert local de ~3 s se termine.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

type FreezeAction = 'suspend' | 'resume';

const HELPER_SOURCE = `using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
static class Freeze {
  [DllImport("ntdll.dll")] static extern int NtSuspendProcess(IntPtr h);
  [DllImport("ntdll.dll")] static extern int NtResumeProcess(IntPtr h);
  static int Main(string[] a) {
    var p = Process.GetProcessById(int.Parse(a[1]));
    return a[0] == "suspend" ? NtSuspendProcess(p.Handle) : NtResumeProcess(p.Handle);
  }
}`;

const CSC_CANDIDATES = [
  'C:\\Windows\\Microsoft.NET\\Framework64\\v4.0.30319\\csc.exe',
  'C:\\Windows\\Microsoft.NET\\Framework\\v4.0.30319\\csc.exe',
];

let helperPath: string | null | undefined;

/** Compile l'outil au premier appel ; null si aucun csc (repli PowerShell). */
function compiledHelper(): string | null {
  if (helperPath !== undefined) return helperPath;
  const csc = CSC_CANDIDATES.find((c) => fs.existsSync(c));
  if (!csc) return (helperPath = null);
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'cubelink-freeze-'));
  const source = path.join(dir, 'freeze.cs');
  const exe = path.join(dir, 'freeze.exe');
  fs.writeFileSync(source, HELPER_SOURCE);
  try {
    execFileSync(csc, ['/nologo', `/out:${exe}`, source], { stdio: 'ignore', timeout: 60_000 });
    helperPath = exe;
  } catch {
    helperPath = null;
  }
  return helperPath;
}

function powershellFreeze(action: FreezeAction, pid: number): void {
  const fn = action === 'suspend' ? 'NtSuspendProcess' : 'NtResumeProcess';
  const script = `$sig='[DllImport("ntdll.dll")] public static extern int ${fn}(IntPtr h);'
$t=Add-Type -MemberDefinition $sig -Name N${fn} -Namespace W -PassThru
$p=[System.Diagnostics.Process]::GetProcessById(${pid})
[void]$t::${fn}($p.Handle)`;
  execFileSync('powershell', ['-NoProfile', '-Command', script], { stdio: 'ignore' });
}

function freeze(action: FreezeAction, pid: number): void {
  const exe = compiledHelper();
  if (exe) execFileSync(exe, [action, String(pid)], { stdio: 'ignore', timeout: 10_000 });
  else powershellFreeze(action, pid);
}

/** Compile l'outil a l'avance, pour que le premier gel soit immediat. */
export function prepareProcessFreeze(): void { compiledHelper(); }
export function suspendProcess(pid: number): void { freeze('suspend', pid); }
export function resumeProcess(pid: number): void { freeze('resume', pid); }
