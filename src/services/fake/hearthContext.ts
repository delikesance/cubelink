// Contexte des groupes Hearth simulés : groupes en mémoire, cartes, versions, lancement simulé.
import type { CoreContext } from "./coreContext";
import type { ModpackUpdate, ModpackVersion, HearthCard, HearthDetail, HearthMember, HearthMemberLite } from "../types";
import { NOW, hex } from "./samples";

export function createHearthContext(c: CoreContext) {
  const { tickMs, friends, listeners, emit } = c;

  const ME: HearthMemberLite = { public_key: hex(9, 64), name: "Moi", online: true };
  const hearthGroups = new Map<string, HearthDetail>();
  /** Groupes dont la personne a confirmé « Héberger quand même » (consommé par le lancement). */
  const hearthConfirmed = new Set<string>();
  const hearthCalls: Array<{ kind: string; args: unknown[] }> = [];
  const packUpdates = new Map<string, ModpackUpdate | null | "offline">();
  const packVersions = new Map<string, ModpackVersion[] | "offline">();
  const packUpdateCalls: Array<{ kind: "apply" | "undo"; args: string[] }> = [];
  /** Exports déjà faits par groupe : le deuxième prend le suffixe « 2 », comme le vrai (jamais d'écrasement). */
  const hearthExports = new Map<string, number>();
  const liteOf = (pk: string): HearthMemberLite => {
    const f = friends.find((x) => x.friend.public_key === pk);
    return { public_key: pk, name: f?.friend.name ?? "Ami", online: f?.presence === "online" };
  };
  const hearthCard = (id: string): HearthDetail => {
    const g = hearthGroups.get(id);
    if (!g) throw new Error("groupe introuvable");
    return g;
  };
  const hearthCards = () => [...hearthGroups.values()].map((g) => ({ ...g.card }));
  const hearthEmit = () => emit(listeners.hearthState, hearthCards());
  /** Recalcule les compteurs de la carte à partir des membres. */
  const hearthSync = (g: HearthDetail) => {
    g.card.members_total = g.members.length;
    g.card.members_online = g.members.filter((m) => !m.is_me && m.online).map((m) => ({ public_key: m.public_key, name: m.name, online: true }));
  };
  const hearthPatch = (id: string, patch: Partial<HearthCard>) => {
    const g = hearthCard(id);
    g.card = { ...g.card, ...patch };
    hearthEmit();
  };
  const newVersion = (g: HearthDetail, kind: "session" | "checkpoint" | "restore") => {
    const number = (g.versions[0]?.number ?? 0) + 1;
    g.versions = [
      { id: `v-${g.card.id}-${number}`, number, kind, author: ME.public_key, author_name: ME.name, created_at: Math.floor(Date.now() / 1000), played_secs: 1800, total_size: 410_000_000, is_head: true, side_branch: false, available: true },
      ...g.versions.map((v) => ({ ...v, is_head: false })),
    ];
    g.card.version = number;
  };
  const makeHearth = (p: Partial<HearthCard> & { id: string; name: string }, d: Partial<Omit<HearthDetail, "card">> = {}): HearthDetail => {
    const members: HearthMember[] = d.members ?? [
      { ...ME, is_me: true, is_creator: true, sync: "ok", version: 1, unseen_days: null },
      ...friends.map((f): HearthMember => ({
        public_key: f.friend.public_key, name: f.friend.name, online: f.presence === "online", is_me: false, is_creator: false,
        sync: "ok", version: 1, unseen_days: f.presence === "online" ? null : 2,
      })),
    ];
    const card: HearthCard = {
      minecraft: "1.21.1", loader: "NeoForge", state: "idle", host: null, players: 0, progress: null, step: null, step_index: null,
      step_count: 3, unclean: null, crash: null, voice_unsupported: false, members_online: [], members_total: members.length, is_creator: true, can_host: true,
      instance_id: "inst-aeronautics", version: 1, orphans: d.orphans?.length ?? 0, ...p,
    };
    const g: HearthDetail = {
      card, members, proposals: [], blocker: null, fork: [], orphans: [],
      versions: [{ id: `v-${p.id}-1`, number: 1, kind: "session", author: ME.public_key, author_name: ME.name, created_at: NOW - 86400, played_secs: 5400, total_size: 380_000_000, is_head: true, side_branch: false, available: true }],
      settings: { keep_background: false, disk_bytes: 380_000_000, outbox_pending: 0, outbox_failed: null, instance_name: "Create: Aeronautics" },
      ...d,
    };
    g.card = card;
    hearthSync(g);
    if (p.members_online) g.card.members_online = p.members_online;
    return g;
  };
  /** Déroule les étapes d'un lancement simulé, puis `done`. Sans minuterie (tickMs = 0) : immédiat. */
  const hearthLaunch = (id: string, steps: string[], done: Partial<HearthCard>) => {
    if (tickMs <= 0) { hearthPatch(id, { step: null, step_index: null, ...done }); return; }
    steps.forEach((label, i) => {
      setTimeout(() => {
        if (!hearthGroups.has(id)) return;
        hearthPatch(id, { state: "launching", step: label, step_index: i, step_count: steps.length });
      }, i * tickMs);
    });
    setTimeout(() => { if (hearthGroups.has(id)) hearthPatch(id, { step: null, step_index: null, ...done }); }, steps.length * tickMs);
  };
  return { ME, hearthGroups, hearthConfirmed, hearthCalls, packUpdates, packVersions, packUpdateCalls, hearthExports, liteOf, hearthCard, hearthCards, hearthEmit, hearthSync, hearthPatch, newVersion, makeHearth, hearthLaunch };
}
