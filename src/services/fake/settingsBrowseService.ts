// Réglages et navigateur de mods simulés.
import type { FakeContext } from "./context";
import type { FakeControls } from "./options";
import type { BrowseInstallResult, Instance, Services } from "../types";
import { HITS, makeVersions, slug } from "./browseHits";
import { makeArt } from "./fakeArt";

type Keys =
  | "settingsGet" | "systemRamMb" | "settingsSet" | "browseSearch" | "browseVersions" | "browseInstall"
  | "browseCheck" | "onBrowseProgress";

export function settingsBrowseService(c: FakeContext): Pick<Services & FakeControls, Keys> {
  const { noExtras, box, tickMs, instances, listeners, sub, emit, need, modsOf, syncCount } = c;

  return {
    settingsGet: async () => ({ ...box.settings }),
    systemRamMb: async () => 16384,
    settingsSet: async (s) => { box.settings = { ...s }; return { ...box.settings }; },

    browseSearch: async (q) => {
      const t = q.query.trim().toLowerCase();
      let all = HITS.filter((h) => h.source === q.source && h.kind === q.kind
        && (!t || h.name.toLowerCase().includes(t) || h.summary.toLowerCase().includes(t)));
      if (q.sort === "downloads") all = [...all].sort((a, b) => b.downloads - a.downloads);
      else if (q.sort === "updated") all = [...all].reverse();
      return { hits: all.slice(q.offset, q.offset + q.limit).map((h) => ({ ...h })), total: all.length };
    },
    browseVersions: async (source, id, kind, minecraft, loader) => {
      const hit = HITS.find((h) => h.source === source && h.id === id && h.kind === kind);
      if (!hit) throw new Error("Projet introuvable.");
      return makeVersions(hit).filter((v) => (!minecraft || v.minecraft.includes(minecraft))
        && (!loader || !v.loaders.length || v.loaders.includes(loader)));
    },
    browseInstall: async (input): Promise<BrowseInstallResult> => {
      const hit = HITS.find((h) => h.source === input.source && h.id === input.id && h.kind === input.kind);
      if (!hit) throw new Error("Projet introuvable.");
      if (!hit.downloadable) throw new Error("Ce projet n'est pas téléchargeable depuis le launcher.");
      const steps = input.kind === "modpack" ? 5 : 2;
      for (let i = 0; i <= steps; i++) {
        emit(listeners.browse, { done: i, total: steps, label: i === steps ? "Terminé" : `Téléchargement de ${hit.name}` });
        if (tickMs > 0) await new Promise((r) => setTimeout(r, tickMs / 5));
      }
      if (input.kind === "modpack") {
        const inst: Instance = {
          ...noExtras, id: `inst-${instances.length + 1}`, name: hit.name, minecraft: "1.21.1",
          loader: { loader: "neoforge", version: "21.1.77" }, ram_mb: 4096, mod_count: 24,
        };
        inst.art = makeArt(`${hit.source}-${hit.id}`, hit.name, hit.author, hit.source === "modrinth" ? "#1bd96a" : "#f16436", hit.source);
        instances.push(inst);
        return {
          instance: { ...inst }, installed: [`${slug(hit.name)}.mrpack`],
          missing: hit.source === "curseforge" ? ["mod-exclusif"] : [],
        };
      }
      const inst = need(input.instance_id ?? instances[0]?.id ?? "");
      const ver = input.version_id?.split("-v")[1] ?? "1.2.0";
      const file = `${slug(hit.name)}-${ver}.${input.kind === "mod" ? "jar" : "zip"}`;
      if (input.kind === "mod") {
        const list = modsOf(inst.id);
        if (!list.some((m) => m.file === file)) list.push({ file, enabled: true, size: 1_200_000, custom: false });
        syncCount(inst.id);
      }
      return { instance: { ...inst }, installed: [file], missing: [] };
    },
    browseCheck: async (source, id, kind, instanceId, versionId) => {
      const hit = HITS.find((h) => h.source === source && h.id === id && h.kind === kind);
      if (!hit || kind !== "mod") return { installed: [], recommended: null, verdicts: [], blockers: [] };
      const prefix = `${slug(hit.name)}-`;
      const installed = modsOf(need(instanceId).id).filter((m) => m.file.startsWith(prefix)).map((m) => m.file.replace(/\.disabled$/, ""));
      const first = makeVersions(hit)[0]?.id ?? null;
      const vid = versionId ?? first;
      return { installed, recommended: versionId ? null : first, verdicts: vid ? [{ version_id: vid, ok: true, problems: [] }] : [], blockers: [] };
    },
    onBrowseProgress: (cb) => sub(listeners.browse, cb),
  };
}
