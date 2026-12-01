// Serveurs de groupe (Hearth) simulés et leurs commandes de test.
import type { FakeContext } from "./context";
import type { FakeControls } from "./options";
import { HEARTH_CONFIRM_HOST, HEARTH_EULA_REQUIRED, HEARTH_HEAD_UNAVAILABLE, HearthLeaveError } from "../types";
import type { Instance, Services, HearthInvite, HearthMember, HearthPackPlan } from "../types";
import { FAKE_MANIFEST_HASH } from "./options";

type Keys =
  | "hearthList" | "hearthDetail" | "hearthWorlds" | "hearthCreate" | "hearthInvites" | "hearthInviteAccept"
  | "hearthInviteDismiss" | "hearthPlay" | "hearthConfirmHost" | "hearthPlayFromPrevious" | "hearthPlayFromVersion"
  | "hearthExportSolo" | "hearthStop" | "hearthUncleanChoice" | "hearthSetInstance" | "hearthAddMember"
  | "hearthRemoveMember" | "hearthLeave" | "hearthForget" | "hearthVote" | "hearthContinueWithout" | "hearthPackLinkLocal" | "hearthPackPlan"
  | "hearthPackInstall" | "hearthPackUpdate" | "hearthRestore" | "hearthResolveFork" | "hearthOrphanPublish"
  | "hearthOrphanDiscard" | "hearthSetBackground" | "hearthEula" | "hearthEulaAccept" | "hearthEnabled"
  | "hearthSetEnabled" | "onHearthState" | "onHearthInvites" | "onHearthHandover" | "onHearthHostPrompt"
  | "onHearthRamWarning" | "seedHearth" | "setHearthCard" | "setHearthDetail" | "emitHearthInvite"
  | "emitHearthHandover" | "emitHearthHostPrompt" | "emitHearthRamWarning" | "setHearthEula"
  | "setHearthHeadUnavailable" | "setHearthBestEffort" | "hearthCalls" | "packUpdateCalls" | "setPackUpdate"
  | "setPackVersions";

export function hearthService(c: FakeContext): Pick<Services & FakeControls, Keys> {
  const { opts, ME, noExtras, box, tickMs, instances, friends, listeners, sub, emit, hearthGroups, hearthConfirmed, hearthCalls, packUpdates, packVersions, packUpdateCalls, hearthExports, liteOf, hearthCard, hearthCards, hearthEmit, hearthSync, hearthPatch, newVersion, makeHearth, hearthLaunch, need, TOTAL_STEPS, progress, startTimer, makeJoinPlan } = c;

  return {
    hearthList: async () => hearthCards(),
    hearthDetail: async (id) => structuredClone(hearthCard(id)),
    hearthWorlds: async (instanceId) => {
      need(instanceId);
      return instanceId === "inst-aeronautics"
        ? [{ name: "Monde de survie", size_bytes: 412_000_000 }, { name: "Test créatif", size_bytes: 38_000_000 }]
        : [];
    },
    hearthCreate: async (input) => {
      hearthCalls.push({ kind: "Create", args: [input] });
      const inst = need(input.instanceId);
      const name = input.name.trim();
      if (!name) throw new Error("Donne un nom au serveur.");
      box.hearthN += 1;
      const picked = input.members.filter((pk) => friends.some((f) => f.friend.public_key === pk));
      const members: HearthMember[] = [
        { ...ME, is_me: true, is_creator: true, sync: "ok", version: 1, unseen_days: null },
        ...picked.map((pk): HearthMember => ({ ...liteOf(pk), is_me: false, is_creator: false, sync: "unknown", version: null, unseen_days: null })),
      ];
      const g = makeHearth({ id: `grp-${box.hearthN}`, name, minecraft: inst.minecraft, loader: inst.loader.loader, instance_id: inst.id }, { members });
      hearthGroups.set(g.card.id, g);
      hearthEmit();
      return { ...g.card };
    },
    hearthInvites: async () => box.hearthInvs.map((i) => ({ ...i })),
    hearthInviteAccept: async (id) => {
      hearthCalls.push({ kind: "InviteAccept", args: [id] });
      const inv = box.hearthInvs.find((i) => i.group_id === id);
      if (!inv) throw new Error("Cette invitation n'est plus valable.");
      box.hearthInvs = box.hearthInvs.filter((i) => i.group_id !== id);
      emit(listeners.hearthInvites, box.hearthInvs.map((i) => ({ ...i })));
      const g = makeHearth({ id, name: inv.name, minecraft: inv.minecraft, loader: inv.loader, is_creator: false, can_host: false, instance_id: null, state: "pack_missing" });
      hearthGroups.set(id, g);
      hearthEmit();
    },
    hearthInviteDismiss: async (id) => {
      hearthCalls.push({ kind: "InviteDismiss", args: [id] });
      box.hearthInvs = box.hearthInvs.filter((i) => i.group_id !== id);
      emit(listeners.hearthInvites, box.hearthInvs.map((i) => ({ ...i })));
    },
    hearthPlay: async (id) => {
      hearthCalls.push({ kind: "Play", args: [id] });
      const g = hearthCard(id);
      const st = g.card.state;
      if (st === "idle" || st === "unclean" || st === "blocked") {
        if (st === "blocked" && !hearthConfirmed.has(id)) {
          const offline = g.members.filter((m) => !m.is_me && !m.online).map((m) => m.name);
          throw new Error(`${HEARTH_CONFIRM_HOST}|alone|${offline.join(";")}`);
        }
        if (!box.hearthEula) throw new Error(HEARTH_EULA_REQUIRED);
        if (box.hearthHeadMissing) {
          const m = box.hearthHeadMissing;
          throw new Error(`${HEARTH_HEAD_UNAVAILABLE}|${m.head}|${m.previous ?? ""}|${m.author}`);
        }
        if (st === "idle" && box.hearthBestEffort && !hearthConfirmed.has(id)) {
          const b = box.hearthBestEffort;
          throw new Error(`${HEARTH_CONFIRM_HOST}|best_effort|${b.acks}|${b.members}|${b.needed}`);
        }
        hearthConfirmed.delete(id);
        hearthLaunch(id, ["Mise à jour du monde", "Démarrage du serveur", "Ouverture de Minecraft"], { state: "hosting", host: { ...ME }, players: 1, unclean: null });
      } else if (st === "hosted") {
        hearthLaunch(id, ["Connexion à l'hôte", "Ouverture de Minecraft"], { state: "hosted", players: g.card.players + 1 });
      } else {
        throw new Error("Ce serveur ne peut pas être lancé pour l'instant.");
      }
    },
    hearthConfirmHost: async (id) => {
      hearthCalls.push({ kind: "ConfirmHost", args: [id] });
      hearthCard(id);
      hearthConfirmed.add(id);
    },
    hearthPlayFromPrevious: async (id) => {
      hearthCalls.push({ kind: "PlayFromPrevious", args: [id] });
      hearthCard(id);
      if (!box.hearthHeadMissing || box.hearthHeadMissing.previous === null) throw new Error("aucune version complète sur ce PC pour repartir : il faut attendre l'auteur");
      if (!box.hearthEula) throw new Error(HEARTH_EULA_REQUIRED);
      box.hearthHeadMissing = null;
      hearthLaunch(id, ["Mise à jour du monde", "Démarrage du serveur", "Ouverture de Minecraft"], { state: "hosting", host: { ...ME }, players: 1, unclean: null });
    },
    hearthPlayFromVersion: async (id, versionId) => {
      hearthCalls.push({ kind: "PlayFromVersion", args: [id, versionId] });
      const g = hearthCard(id);
      const v = g.versions.find((x) => x.id === versionId);
      if (!v) throw new Error("cette version n'existe plus");
      if (!v.available) throw new Error(`Le contenu de la version ${v.number} n'est plus sur ce PC : elle ne peut pas servir de départ.`);
      if (v.is_head) throw new Error("C'est déjà la version actuelle : clique sur Jouer.");
      if (!box.hearthEula) throw new Error(HEARTH_EULA_REQUIRED);
      hearthLaunch(id, ["Mise à jour du monde", "Démarrage du serveur", "Ouverture de Minecraft"], { state: "hosting", host: { ...ME }, players: 1, unclean: null });
    },
    hearthExportSolo: async (id, versionId) => {
      hearthCalls.push({ kind: "ExportSolo", args: versionId === undefined ? [id] : [id, versionId] });
      const g = hearthCard(id);
      if (!g.card.instance_id) throw new Error("Choisis d'abord l'instance de ce groupe : l'export s'écrit dans ses mondes.");
      let v = versionId === undefined ? g.versions.find((x) => x.is_head) : g.versions.find((x) => x.id === versionId);
      if (!v) throw new Error("cette version n'existe plus");
      let fallback = false;
      if (versionId !== undefined && !v.available) throw new Error(`Le contenu de la version ${v.number} n'est plus sur ce PC : elle ne peut pas être exportée.`);
      if (versionId === undefined && !v.available) {
        v = g.versions.find((x) => x.available && !x.is_head);
        if (!v) throw new Error("aucune version de ce monde n'est complète sur ce PC : il faut d'abord la recevoir");
        fallback = true;
      }
      hearthExports.set(id, (hearthExports.get(id) ?? 0) + 1);
      const n = hearthExports.get(id)!;
      return { world_name: `${g.card.name} (export du groupe)${n > 1 ? ` ${n}` : ""}`, version_number: v.number, fallback, has_player: true };
    },
    hearthStop: async (id) => {
      hearthCalls.push({ kind: "Stop", args: [id] });
      hearthCard(id);
      hearthPatch(id, { state: "idle", host: null, players: 0 });
    },
    hearthUncleanChoice: async (id, choice) => {
      hearthCalls.push({ kind: "UncleanChoice", args: [id, choice] });
      hearthCard(id);
      if (choice === "wait") return;
      if (!box.hearthEula) throw new Error(HEARTH_EULA_REQUIRED);
      hearthLaunch(id, ["Mise à jour du monde", "Démarrage du serveur", "Ouverture de Minecraft"], { state: "hosting", host: { ...ME }, players: 1, unclean: null });
    },
    hearthSetInstance: async (id, instanceId) => {
      hearthCalls.push({ kind: "SetInstance", args: [id, instanceId] });
      const inst = need(instanceId);
      const g = hearthCard(id);
      g.settings.instance_name = inst.name;
      hearthPatch(id, { instance_id: instanceId, can_host: true, state: g.card.state === "pack_missing" ? "idle" : g.card.state });
    },
    hearthAddMember: async (id, pk) => {
      hearthCalls.push({ kind: "AddMember", args: [id, pk] });
      const g = hearthCard(id);
      if (g.members.some((m) => m.public_key === pk)) throw new Error("Déjà dans le groupe.");
      if (!friends.some((f) => f.friend.public_key === pk)) throw new Error("Ami introuvable.");
      g.members = [...g.members, { ...liteOf(pk), is_me: false, is_creator: false, sync: "unknown", version: null, unseen_days: null }];
      hearthSync(g);
      hearthEmit();
    },
    hearthRemoveMember: async (id, pk) => {
      hearthCalls.push({ kind: "RemoveMember", args: [id, pk] });
      const g = hearthCard(id);
      g.members = g.members.filter((m) => m.public_key !== pk);
      hearthSync(g);
      hearthEmit();
    },
    hearthLeave: async (id, force) => {
      hearthCalls.push({ kind: "Leave", args: force ? [id, true] : [id] });
      const g = hearthCard(id);
      // Comme Rust : le dernier membre ne peut pas quitter, rien n'est supprimé.
      if (g.members.length <= 1) throw new HearthLeaveError("last_member");
      // Comme Rust : une partie encore en file n'est pas jetée sans `force`.
      if (!force && g.settings.outbox_pending > 0) throw new HearthLeaveError("outbox_pending");
      // Comme Rust : une fin de partie non publiée, gardée de côté, n'est pas supprimée sans `force`.
      if (!force && g.orphans.length > 0) throw new HearthLeaveError("orphan_pending");
      hearthGroups.delete(id);
      hearthEmit();
    },
    hearthForget: async (id) => {
      hearthCalls.push({ kind: "Forget", args: [id] });
      hearthCard(id);
      hearthGroups.delete(id);
      hearthEmit();
    },
    hearthVote: async (id, proposalId) => {
      hearthCalls.push({ kind: "Vote", args: [id, proposalId] });
      const g = hearthCard(id);
      const p = g.proposals.find((x) => x.id === proposalId);
      if (!p) throw new Error("Cette décision n'existe plus.");
      p.approvals += 1;
      p.i_voted = true;
      if (p.approvals >= p.needed) {
        g.proposals = g.proposals.filter((x) => x.id !== proposalId);
        if (p.kind === "continue_without") g.blocker = null;
      }
      hearthEmit();
    },
    hearthContinueWithout: async (id, pk) => {
      hearthCalls.push({ kind: "ContinueWithout", args: [id, pk] });
      const g = hearthCard(id);
      g.proposals = [...g.proposals, { id: `prop-${++box.hearthN}`, kind: "continue_without", subject: liteOf(pk), approvals: 1, needed: Math.floor(g.members.length / 2) + 1, i_voted: true, can_vote: true }];
      hearthEmit();
    },
    hearthPackLinkLocal: async (id) => {
      hearthCalls.push({ kind: "PackLinkLocal", args: [id] });
      const g = hearthCard(id);
      const inst = instances.find((i) => i.id === opts.hearthLocalPack);
      if (!inst) return null;
      g.settings.instance_name = inst.name;
      hearthPatch(id, { instance_id: inst.id, can_host: true, state: "idle" });
      return inst.name;
    },
    hearthPackPlan: async (id): Promise<HearthPackPlan> => {
      const from = hearthCard(id).members.find((m) => !m.is_me && m.online);
      if (!from) throw new Error("Aucun membre en ligne n'a le modpack du groupe : réessaie quand l'un d'eux est connecté.");
      return { from: { public_key: from.public_key, name: from.name, online: true }, plan: makeJoinPlan(from.public_key) };
    },
    // Comme le backend : refuse un autre manifeste, et des mods inconnus sans la case de confiance ; à la fin, l'instance est créée et liée.
    hearthPackInstall: async (id, from, manifestHash, acceptUnknown) => {
      hearthCalls.push({ kind: "PackInstall", args: [id, from, manifestHash, acceptUnknown] });
      const g = hearthCard(id);
      if (manifestHash !== FAKE_MANIFEST_HASH) throw new Error("Le modpack du membre a changé depuis l'affichage du plan : vérifie le nouveau plan avant d'installer.");
      const trusted = friends.find((x) => x.friend.public_key === from)?.friend.trust === "always";
      if (!acceptUnknown && !trusted) throw new Error("Des mods inconnus ou non vérifiés demandent ton accord : coche la case de confiance pour les installer.");
      const inst: Instance = {
        ...noExtras, id: `inst-${instances.length + 1}`, name: g.card.name, minecraft: g.card.minecraft,
        loader: { loader: g.card.loader.toLowerCase() as Instance["loader"]["loader"], version: "21.1.77" }, ram_mb: 4096, mod_count: 24,
      };
      instances.push(inst);
      const link = () => hearthPatch(id, { instance_id: inst.id, state: "idle", can_host: true });
      box.step = 0;
      emit(listeners.transfer, progress("preparing"));
      if (tickMs <= 0) { link(); emit(listeners.transfer, progress("done")); return; }
      startTimer();
      setTimeout(link, tickMs * (TOTAL_STEPS + 1));
    },
    hearthPackUpdate: async (id, instanceId) => {
      hearthCalls.push({ kind: "PackUpdate", args: [id, instanceId] });
      need(instanceId);
      const g = hearthCard(id);
      g.proposals = [...g.proposals, { id: `prop-${++box.hearthN}`, kind: "pack_update", subject: null, approvals: 1, needed: Math.floor(g.members.length / 2) + 1, i_voted: true, can_vote: true }];
      hearthEmit();
    },
    hearthRestore: async (id, versionId) => {
      hearthCalls.push({ kind: "Restore", args: [id, versionId] });
      const g = hearthCard(id);
      if (!g.versions.some((v) => v.id === versionId)) throw new Error("Version introuvable.");
      newVersion(g, "restore");
      hearthEmit();
    },
    hearthResolveFork: async (id, versionId) => {
      hearthCalls.push({ kind: "ResolveFork", args: [id, versionId] });
      const g = hearthCard(id);
      if (!g.fork.some((b) => b.version_id === versionId)) throw new Error("Version introuvable.");
      g.fork = [];
      hearthPatch(id, { state: "idle" });
    },
    hearthOrphanPublish: async (id, orphanId) => {
      hearthCalls.push({ kind: "OrphanPublish", args: [id, orphanId] });
      const g = hearthCard(id);
      if (!g.orphans.some((o) => o.id === orphanId)) throw new Error("Cette partie n'existe plus sur ce PC.");
      g.orphans = g.orphans.filter((o) => o.id !== orphanId);
      g.card.orphans = g.orphans.length;
      newVersion(g, "session");
      hearthEmit();
    },
    hearthOrphanDiscard: async (id, orphanId) => {
      hearthCalls.push({ kind: "OrphanDiscard", args: [id, orphanId] });
      const g = hearthCard(id);
      if (!g.orphans.some((o) => o.id === orphanId)) throw new Error("Cette partie n'existe plus sur ce PC.");
      g.orphans = g.orphans.filter((o) => o.id !== orphanId);
      g.card.orphans = g.orphans.length;
      hearthEmit();
    },
    hearthSetBackground: async (id, on) => {
      hearthCalls.push({ kind: "SetBackground", args: [id, on] });
      hearthCard(id).settings.keep_background = on;
      hearthEmit();
    },
    hearthEula: async () => ({ accepted: box.hearthEula, url: "https://aka.ms/MinecraftEULA" }),
    hearthEulaAccept: async () => { hearthCalls.push({ kind: "EulaAccept", args: [] }); box.hearthEula = true; },
    hearthEnabled: async () => box.hearthOn,
    hearthSetEnabled: async (enabled) => { hearthCalls.push({ kind: "SetEnabled", args: [enabled] }); box.hearthOn = enabled; hearthEmit(); },
    onHearthState: (cb) => sub(listeners.hearthState, cb),
    onHearthInvites: (cb) => sub(listeners.hearthInvites, cb),
    onHearthHandover: (cb) => sub(listeners.hearthHandover, cb),
    onHearthHostPrompt: (cb) => sub(listeners.hearthHostPrompt, cb),
    onHearthRamWarning: (cb) => sub(listeners.hearthRamWarning, cb),
    seedHearth: (p, d) => {
      const g = makeHearth(p, d);
      hearthGroups.set(g.card.id, g);
      hearthEmit();
      return { ...g.card };
    },
    setHearthCard: (id, patch) => hearthPatch(id, patch),
    setHearthDetail: (id, patch) => {
      const g = hearthCard(id);
      Object.assign(g, patch);
      if (patch.members) hearthSync(g);
      hearthEmit();
    },
    emitHearthInvite: (p) => {
      const inv: HearthInvite = {
        name: "Serveur des potes", from: liteOf(friends[0]!.friend.public_key), members: 3, minecraft: "1.21.1", loader: "NeoForge",
        received_at: Math.floor(Date.now() / 1000), ...p,
      };
      box.hearthInvs = [...box.hearthInvs.filter((i) => i.group_id !== inv.group_id), inv];
      emit(listeners.hearthInvites, box.hearthInvs.map((i) => ({ ...i })));
      return { ...inv };
    },
    emitHearthHandover: (e) => emit(listeners.hearthHandover, e),
    emitHearthHostPrompt: (e) => emit(listeners.hearthHostPrompt, e),
    emitHearthRamWarning: (e) => emit(listeners.hearthRamWarning, e),
    setHearthEula: (a) => { box.hearthEula = a; },
    setHearthHeadUnavailable: (i) => { box.hearthHeadMissing = i; },
    setHearthBestEffort: (i) => { box.hearthBestEffort = i; },
    hearthCalls,
    packUpdateCalls,
    setPackUpdate: (id, u) => { packUpdates.set(id, u); },
    setPackVersions: (id, list) => { packVersions.set(id, list); },
  };
}
