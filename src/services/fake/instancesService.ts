// Instances, import depuis les autres lanceurs, jeu en cours, cache et réseau simulés.
import type { FakeContext } from "./context";
import type { FakeControls } from "./options";
import type { CreateInstanceInput, Instance, Services } from "../types";
import { KNOWN_ART, makeArt, svgImage } from "./fakeArt";

type Keys =
  | "instancesList" | "instancesCreate" | "instancesImportMrpack" | "launcherImportScan" | "launcherImportRun"
  | "instancesLaunch" | "instancesKill" | "instancesDelete" | "instancesUpdate" | "instancesArtImage"
  | "instancesArtSet" | "instancesArtLookup" | "instancesOpenFolder" | "instancesLogs" | "minecraftVersions"
  | "netTest" | "cacheSize" | "cacheClear" | "gameSwitch" | "gameCurrent" | "gameClose" | "gameJoinFriend"
  | "instancesDescription" | "gameCalls" | "onLaunchState" | "onLaunchLog" | "onImportWarning" | "onImportProgress"
  | "onImportDeferred" | "onUnknownMods";

export function instancesService(c: FakeContext): Pick<Services & FakeControls, Keys> {
  const { noExtras, opts, box, tickMs, instances, gameCalls, listeners, sub, emit, logs, launchTimers, pushLog, clearLaunch, need, detected, artOf } = c;

  return {
    instancesList: async () => instances.map((i) => ({ ...i })),
    instancesCreate: async (input: CreateInstanceInput) => {
      if (!input.name.trim()) throw new Error("Le nom de l'instance est obligatoire.");
      const inst: Instance = { ...noExtras, id: `inst-${instances.length + 1}`, ...input, mod_count: 0 };
      instances.push(inst);
      emit(listeners.importProgress, { message: "Téléchargement du jeu…" });
      // Simulation d'une préparation qui échoue (réseau coupé) : l'instance est conservée.
      if (/hors ligne|offline/i.test(input.name)) emit(listeners.importDeferred, { instance_id: inst.id, message: "réseau indisponible" });
      return { ...inst };
    },
    instancesImportMrpack: async (path) => {
      if (!/\.(mrpack|zip)$/i.test(path)) throw new Error("Fichier .mrpack ou .zip attendu.");
      if (/manquant|missing/i.test(path)) emit(listeners.warning, { missing: ["sodium", "iris"] });
      const inst: Instance = {
        ...noExtras, id: `inst-${instances.length + 1}`, name: "Pack importé", minecraft: "1.21.1",
        loader: { loader: "fabric", version: "0.16.5" }, ram_mb: 4096, mod_count: 12,
      };
      instances.push(inst);
      emit(listeners.importProgress, { message: "Téléchargement du jeu…" });
      if (/differe|deferred/i.test(path)) emit(listeners.importDeferred, { instance_id: inst.id, message: "réseau indisponible" });
      return { ...inst };
    },
    launcherImportScan: async (path) => {
      if (path && path.trim()) return (opts.manualInstances ?? (/rien|empty|vide/i.test(path) ? [] : detected.slice(0, 1))).map((d) => ({ ...d }));
      return detected.map((d) => ({ ...d }));
    },
    launcherImportRun: async (path, _launcher, o) => {
      const d = [...detected, ...(opts.manualInstances ?? [])].find((x) => x.path === path);
      if (!d) throw new Error("Ce dossier n'est pas une instance lisible de ce lanceur.");
      if (d.unsupported) throw new Error(d.unsupported);
      const total = Math.max(1, d.mod_count + 2);
      for (const done of [Math.ceil(total / 2), total]) emit(listeners.browse, { done, total, label: "Import de l'instance" });
      const inst: Instance = {
        ...noExtras, id: `inst-${instances.length + 1}`, name: o?.name?.trim() || d.name, minecraft: d.minecraft,
        loader: d.loader.loader !== "vanilla" && !d.loader.version ? { ...d.loader, version: "0.16.5" } : { ...d.loader },
        ram_mb: o?.ram_mb ?? 4096, mod_count: d.mod_count,
      };
      instances.push(inst);
      return { ...inst };
    },
    instancesLaunch: async (id) => {
      if (!instances.some((i) => i.id === id)) throw new Error("Instance introuvable.");
      clearLaunch(id);
      box.current = id;
      emit(listeners.launch, { id, state: "preparing" });
      pushLog(id, "[Cubelink] Préparation du jeu…");
      if (tickMs > 0) {
        launchTimers.set(id, [
          setTimeout(() => { emit(listeners.launch, { id, state: "running" }); pushLog(id, "[Minecraft] Démarrage de Minecraft…"); }, tickMs),
          setTimeout(() => pushLog(id, "[Minecraft] Chargement des mods…"), tickMs * 2),
        ]);
      }
    },
    instancesKill: async (id) => {
      need(id);
      clearLaunch(id);
      pushLog(id, "[Cubelink] Processus arrêté.");
      emit(listeners.launch, { id, state: "exited" });
    },
    instancesDelete: async (id) => {
      const inst = need(id);
      clearLaunch(id);
      instances.splice(instances.indexOf(inst), 1);
      logs.delete(id);
    },
    instancesUpdate: async (id, patch) => {
      const inst = need(id);
      if (patch.name !== undefined) {
        if (!patch.name.trim()) throw new Error("Le nom de l'instance est obligatoire.");
        inst.name = patch.name.trim();
      }
      if (patch.ram_mb !== undefined) inst.ram_mb = patch.ram_mb;
      if (patch.java_path !== undefined) inst.java_path = patch.java_path.trim() || null;
      if (patch.jvm_args !== undefined) inst.jvm_args = patch.jvm_args;
      if (patch.wrapper !== undefined) inst.wrapper = patch.wrapper;
      return { ...inst };
    },
    instancesArtImage: async (id, file) => {
      const art = artOf(id).art;
      if (!art) throw new Error("Cette instance n'a pas d'illustration.");
      if (file !== art.icon && !art.screenshots.includes(file)) throw new Error("Image introuvable.");
      return svgImage(art.color ?? "#555555", art.title, file);
    },
    instancesArtSet: async (id, path, role) => {
      const inst = artOf(id);
      const file = path.split(/[\\/]/).pop() ?? path;
      if (!/\.(png|jpe?g|webp|gif)$/i.test(file)) throw new Error("Image attendue (png, jpg, webp ou gif).");
      const art = inst.art ?? { ...makeArt(`custom-${id}`, inst.name, "", "#6c5ce7", "custom"), icon: null, screenshots: [] };
      art.title = inst.name;
      if (role === "icon") art.icon = file;
      else art.screenshots = [file, ...art.screenshots.filter((x) => x !== file)];
      inst.art = { ...art, source: art.source === "custom" ? "custom" : art.source };
      return { ...inst };
    },
    instancesArtLookup: async (id) => {
      const inst = artOf(id);
      const name = inst.name.trim().toLowerCase();
      const k = KNOWN_ART.find((x) => name.includes(x.match));
      if (!k) throw new Error(`Aucun modpack correspondant à « ${inst.name} » trouvé. Choisis une image à la main.`);
      inst.art = makeArt(k.id, k.title, k.author, k.color, k.source);
      return { ...inst };
    },
    instancesOpenFolder: async (id) => { need(id); },
    instancesLogs: async (id) => {
      need(id);
      return (logs.get(id) ?? ["[Cubelink] Aucun lancement pour le moment."]).join("\n");
    },
    minecraftVersions: async () => ["1.21.4", "1.21.1", "1.20.6", "1.20.1", "1.19.4", "1.18.2"],

    netTest: async () => ({ ipv6: false, ipv4_public: false, port_mapped: true }),
    cacheSize: async () => box.cacheBytes,
    cacheClear: async () => { const freed = box.cacheBytes; box.cacheBytes = 0; return freed; },
    gameSwitch: async (id) => { need(id); gameCalls.push({ kind: "switch", arg: id }); },
    gameCurrent: async () => box.current,
    gameClose: async () => {
      const id = box.current;
      if (!id) return;
      gameCalls.push({ kind: "close", arg: id });
      clearLaunch(id);
      emit(listeners.launch, { id, state: "exited" });
    },
    gameJoinFriend: async (pk, instanceId) => { gameCalls.push({ kind: "join", arg: pk, instanceId }); },
    instancesDescription: async (id) => {
      const art = artOf(id).art;
      if (!art || art.source === "custom") return null;
      return `<h2>${art.title}</h2><p>${art.summary}</p><ul><li>Plus de 90 mods</li><li>Quêtes</li></ul><p><a href="https://modrinth.com" target="_blank" rel="noopener noreferrer">Page du projet</a></p>`;
    },
    gameCalls,
    onLaunchState: (cb) => sub(listeners.launch, cb),
    onLaunchLog: (cb) => sub(listeners.log, cb),
    onImportWarning: (cb) => sub(listeners.warning, cb),
    onImportProgress: (cb) => sub(listeners.importProgress, cb),
    onImportDeferred: (cb) => sub(listeners.importDeferred, cb),
    onUnknownMods: (cb) => sub(listeners.unknown, cb),
  };
}
