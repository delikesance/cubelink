// Mods, mises à jour de modpack et packs de ressources simulés.
import type { FakeContext } from "./context";
import type { FakeControls } from "./options";
import type { FixResult, ModEntry, PackEntry, Services } from "../types";

type Keys =
  | "modsList" | "modsIcon" | "modsCheck" | "modsToggle" | "modsFixPlan" | "modsFixApply" | "modsFixUndo"
  | "modpackUpdateCheck" | "modpackUpdateApply" | "modpackVersions" | "modpackUpdateUndo" | "modsRemove" | "modsAdd"
  | "packsList" | "packsAdd" | "packsRemove" | "onModsFixProgress";

export function modsService(c: FakeContext): Pick<Services & FakeControls, Keys> {
  const { listeners, sub, emit, packUpdates, packVersions, packUpdateCalls, need, modsOf, modFile, fixed, FIX_ADDED, FIX_PLAN, checkOf, syncCount, packsOf } = c;

  return {
    modsList: async (id) => modsOf(id).map((m) => ({ ...m })),
    modsIcon: async () => null,
    modsCheck: async (id) => checkOf(id),
    modsToggle: async (id, file, enabled) => { modFile(id, file).enabled = enabled; },
    modsFixPlan: async (id) => {
      need(id);
      if (id !== "inst-aeronautics") return { plan_id: "plan-vide", actions: [], unresolved: [] };
      return structuredClone(FIX_PLAN);
    },
    modsFixApply: async (id, _planId, actionIds): Promise<FixResult> => {
      const list = modsOf(id);
      const picked = FIX_PLAN.actions.filter((a) => actionIds.includes(a.id));
      const total = picked.length;
      const applied: string[] = [];
      const failed: FixResult["failed"] = [];
      let done = 0;
      for (const a of picked) {
        emit(listeners.fix, { done, total, label: a.title });
        done++;
        if (a.id === "update-waystones") { failed.push({ title: a.title, error: "Téléchargement impossible (hors ligne ?)." }); continue; }
        if (a.id === "enable-lithium") modFile(id, "lithium-1.3.0.jar").enabled = true;
        if (a.id === "install-sodium" && !list.some((m) => m.file === FIX_ADDED)) list.push({ file: FIX_ADDED, enabled: true, size: 1_100_000, custom: false });
        applied.push(a.title);
      }
      emit(listeners.fix, { done: total, total, label: "Terminé" });
      if (applied.length) { fixed.add(id); syncCount(id); }
      const check = checkOf(id);
      return { applied, failed, backup_id: applied.length ? "backup-demo" : null, check };
    },
    modsFixUndo: async (id) => {
      const list = modsOf(id);
      fixed.delete(id);
      const lith = list.find((m) => m.file === "lithium-1.3.0.jar");
      if (lith) lith.enabled = false;
      const k = list.findIndex((m) => m.file === FIX_ADDED);
      if (k >= 0) list.splice(k, 1);
      syncCount(id);
      return checkOf(id);
    },
    modpackUpdateCheck: async (id) => {
      need(id);
      const u = packUpdates.get(id) ?? null;
      if (u === "offline") throw new Error("réseau : hors ligne");
      return u;
    },
    modpackUpdateApply: async (id, versionId) => {
      packUpdateCalls.push({ kind: "apply", args: [id, versionId] });
      need(id);
      packUpdates.set(id, null);
      const list = packVersions.get(id);
      if (Array.isArray(list)) packVersions.set(id, list.map((v) => ({ ...v, installed: v.version_id === versionId })));
      // Identifiant numérique = fichier CurseForge : un mod non redistribuable reste à télécharger soi-même.
      const missing = /^\d+$/.test(versionId) ? ["mods/mod-exclusif.jar"] : [];
      return { added: 3, removed: 1, replaced: 12, kept: ["config/sodium-options.json"], missing, backup_id: "pack-backup-demo" };
    },
    modpackVersions: async (id) => {
      need(id);
      const list = packVersions.get(id) ?? [];
      if (list === "offline") throw new Error("réseau : hors ligne");
      return list.map((v) => ({ ...v }));
    },
    modpackUpdateUndo: async (id, backupId) => {
      packUpdateCalls.push({ kind: "undo", args: [id, backupId] });
      return { ...need(id) };
    },
    modsRemove: async (id, file) => {
      const m = modFile(id, file);
      const list = modsOf(id);
      list.splice(list.indexOf(m), 1);
      syncCount(id);
    },
    modsAdd: async (id, path) => {
      const list = modsOf(id);
      const file = path.split(/[\\/]/).pop() ?? path;
      if (!/\.jar$/i.test(file)) throw new Error("Fichier .jar attendu.");
      if (list.some((m) => m.file === file)) throw new Error("Ce mod est déjà présent.");
      const m: ModEntry = { file, enabled: true, size: 250_000, custom: true };
      list.push(m);
      syncCount(id);
      return { ...m };
    },
    packsList: async (id, kind) => packsOf(id, kind).map((p) => ({ ...p })),
    packsAdd: async (id, kind, path) => {
      const list = packsOf(id, kind);
      const file = path.split(/[\\/]/).pop() ?? path;
      if (!/\.zip$/i.test(file)) throw new Error("Fichier .zip attendu.");
      if (list.some((p) => p.file === file)) throw new Error("Ce pack est déjà présent.");
      const p: PackEntry = { file, size: 1_500_000, is_dir: false, custom: true };
      list.push(p);
      return { ...p };
    },
    packsRemove: async (id, kind, file) => {
      const list = packsOf(id, kind);
      const i = list.findIndex((p) => p.file === file);
      if (i < 0) throw new Error("Pack introuvable.");
      list.splice(i, 1);
    },
    onModsFixProgress: (cb) => sub(listeners.fix, cb),
  };
}
