// Contexte du jeu simulé : logs et lancement, mods et packs en mémoire, transfert simulé.
import type { CoreContext } from "./coreContext";
import type { FixPlan, ModCheck, ModEntry, ModIssue, PackEntry, PackKind, JoinPlan, JoinWarning, TransferProgress } from "../types";
import { DEFAULT_DETECTED, makeManifest } from "./samples";
import { FAKE_MANIFEST_HASH } from "./options";

export function createGameContext(c: CoreContext) {
  const { opts, box, tickMs, instances, friends, listeners, emit } = c;

  // --- jeu simulé : logs et lancement ---
  const logs = new Map<string, string[]>();
  const launchTimers = new Map<string, ReturnType<typeof setTimeout>[]>();
  const pushLog = (id: string, line: string) => {
    logs.set(id, [...(logs.get(id) ?? []), line]);
    emit(listeners.log, { id, line });
  };
  const clearLaunch = (id: string) => {
    if (box.current === id) box.current = null;
    launchTimers.get(id)?.forEach(clearTimeout);
    launchTimers.delete(id);
  };
  const need = (id: string) => {
    const inst = instances.find((i) => i.id === id);
    if (!inst) throw new Error("Instance introuvable.");
    return inst;
  };

  const detected = opts.detectedInstances ?? DEFAULT_DETECTED;
  const mods = new Map<string, ModEntry[]>();
  mods.set("inst-aeronautics", [
    ...["create", "sodium", "iris", "lithium", "jade", "xaero-minimap", "waystones", "farmers-delight"].map((n, i) => (
      { file: `${n}-1.${i}.0.jar`, enabled: i !== 3, size: 800_000 + i * 345_678, custom: false }
    )),
    { file: "mod-maison.jar", enabled: true, size: 52_340, custom: true },
  ]);
  const modsOf = (id: string) => {
    need(id);
    if (!mods.has(id)) mods.set(id, []);
    return mods.get(id)!;
  };
  const modFile = (id: string, file: string) => {
    const m = modsOf(id).find((x) => x.file === file);
    if (!m) throw new Error("Mod introuvable.");
    return m;
  };
  /** Corrections appliquées par instance (le contrôle de démo ne signale alors plus les erreurs). */
  const fixed = new Set<string>();
  const FIX_ADDED = "sodium-0.6.0.jar";
  const FIX_PLAN: FixPlan = {
    plan_id: "plan-demo",
    actions: [
      { id: "enable-lithium", kind: "enable", title: "Activer Lithium", detail: "Requis par Iris.", file: "lithium-1.3.0.jar", issue_files: ["iris-1.2.0.jar"] },
      { id: "install-sodium", kind: "install", title: "Installer Sodium 0.6.0 (Modrinth)", detail: "Iris en a besoin.", source: "modrinth", file: FIX_ADDED, issue_files: ["iris-1.2.0.jar"] },
      { id: "update-waystones", kind: "update", title: "Mettre à jour Waystones vers 1.7.0 (CurseForge)", detail: "Version prévue pour Minecraft 1.21.", source: "curseforge", file: "waystones-1.7.0.jar", issue_files: ["waystones-1.6.0.jar"] },
    ],
    unresolved: [
      { file: "sodium-1.1.0.jar", mod_name: "Sodium", message: "Incompatible avec « Xaero's Minimap ».", reason: "Choisis lequel garder : la correction automatique ne décide pas." },
      { file: "create-1.0.0.jar", mod_name: "Create", message: "Version trop ancienne pour Minecraft 1.21.1.", reason: "Fichier non distribuable : à télécharger depuis la page du mod.", page_url: "https://www.curseforge.com/minecraft/mc-mods/create" },
    ],
  };
  const checkOf = (id: string): ModCheck => {
    const list = modsOf(id);
    const has = (f: string) => list.some((m) => m.file === f);
    const issues: ModIssue[] = [];
    if (id === "inst-aeronautics") {
      if (!fixed.has(id) && has("iris-1.2.0.jar")) issues.push({ file: "iris-1.2.0.jar", mod_name: "Iris", kind: "missing_dep", severity: "error", message: "Il lui manque le mod « Sodium » en version 0.6 ou plus.", });
      if (!fixed.has(id) && has("sodium-1.1.0.jar") && has("xaero-minimap-1.5.0.jar")) issues.push({ file: "sodium-1.1.0.jar", mod_name: "Sodium", kind: "incompatible", severity: "error", message: "Incompatible avec « Xaero's Minimap ».", related: "xaero-minimap-1.5.0.jar" });
      if (has("waystones-1.6.0.jar")) issues.push({ file: "waystones-1.6.0.jar", mod_name: "Waystones", kind: "wrong_minecraft", severity: "warning", message: "Prévu pour Minecraft 1.20 : il peut ne pas fonctionner." });
    }
    return { issues, checked: list.filter((m) => m.enabled).length };
  };
  const syncCount = (id: string) => { need(id).mod_count = modsOf(id).length; };
  const packs = new Map<string, PackEntry[]>([
    ["inst-aeronautics:resourcepack", [{ file: "Faithful 64x.zip", size: 4_200_000, is_dir: false, custom: false }]],
    ["inst-aeronautics:shader", [{ file: "ComplementaryReimagined.zip", size: 1_300_000, is_dir: false, custom: false }]],
  ]);
  const packsOf = (id: string, kind: PackKind) => {
    need(id);
    const key = `${id}:${kind}`;
    if (!packs.has(key)) packs.set(key, []);
    return packs.get(key)!;
  };

  // --- transfert simulé ---
  const TOTAL_STEPS = 10;
  const files_total = 3, bytes_total = 3_000_000;
  function progress(phase: TransferProgress["phase"]): TransferProgress {
    const ratio = phase === "done" ? 1 : box.step / TOTAL_STEPS;
    return {
      phase,
      files_done: Math.floor(ratio * files_total), files_total,
      bytes_done: Math.floor(ratio * bytes_total), bytes_total,
      speed_bps: phase === "receiving" ? 1_500_000 : 0,
    };
  }
  function stopTimer() { if (box.timer) { clearInterval(box.timer); box.timer = null; } }
  function startTimer() {
    stopTimer();
    if (tickMs <= 0) return;
    box.timer = setInterval(() => {
      box.step += 1;
      if (box.step >= TOTAL_STEPS) {
        stopTimer();
        emit(listeners.transfer, progress("done"));
      } else {
        emit(listeners.transfer, progress("receiving"));
      }
    }, tickMs);
  }

  const makeJoinPlan = (pk: string): JoinPlan => {
    // Comme le backend : disque d'abord (reçu + 1 Gio de marge), puis compte hors ligne actif.
    const warnings: JoinWarning[] = [];
    const need = bytes_total + 1_073_741_824;
    if (opts.freeDiskBytes !== undefined && opts.freeDiskBytes < need) warnings.push({ kind: "disk", need, free: opts.freeDiskBytes });
    if (box.accounts.find((a) => a.id === box.active)?.kind === "offline") warnings.push({ kind: "offline_account" });
    const friendTrusted = friends.find((x) => x.friend.public_key === pk)?.friend.trust === "always";
    return {
      manifest: makeManifest(), manifest_hash: FAKE_MANIFEST_HASH, cached: 91, to_receive: 3, to_receive_bytes: bytes_total,
      unknown_mods: friendTrusted ? [] : ["mods/mod-maison.jar"],
      unknown_unchecked: [],
      unknown_scripts: [],
      unknown_trusted: [],
      unknown_friend_trusted: friendTrusted ? ["mods/mod-maison.jar"] : [],
      warnings,
    };
  };

  const artOf = (id: string) => need(id);
  return { logs, launchTimers, pushLog, clearLaunch, need, detected, mods, modsOf, modFile, fixed, FIX_ADDED, FIX_PLAN, checkOf, syncCount, packs, packsOf, TOTAL_STEPS, files_total, bytes_total, progress, stopTimer, startTimer, makeJoinPlan, artOf };
}
