// État modifiable du faux service : les variables réassignées par les commandes, réunies dans un seul objet partagé.
import type { AccountInfo, HostGuest, Invite, JoinAnswer, JoinRequest, FriendRequest, Settings, StageState, UpdateState, HearthInvite } from "../types";
import { makeRequest } from "./samples";
import type { FakeOptions } from "./options";

export function createFakeState(opts: FakeOptions) {
  const requestCount = opts.requestCount ?? 1000;
  const accounts0: AccountInfo[] = (opts.accounts ?? []).map((a) => ({ ...a }));
  return {
    accounts: accounts0,
    active: (accounts0[0]?.id ?? null) as string | null,
    codeN: 1,
    pendingLink: null as string | null,
    cacheBytes: opts.cacheBytes ?? 12_400_000_000,
    settings: {
    language: "fr", default_ram_mb: 0, java_path: null, ram_auto_migrated: true,
    trust_default: "ask", close_on_launch: false, share_mods: true, lan_auto: true,
    overlay_enabled: true, overlay_hotkey: "Ctrl+Shift+C", embedded_game: true, start_with_os: true, open_to_all_friends: false,
  } as Settings,
    requests: Array.from({ length: requestCount }, (_, i) => makeRequest(i)) as FriendRequest[],
    invites: [] as Invite[],
    inviteN: 0,
    joinRequests: [] as JoinRequest[],
    joinAnswer: "accepted" as JoinAnswer | "hold",
    hostGuests: [] as HostGuest[],
    joinAsks: [] as string[],
    identityStaged: false,
    savePath: undefined as string | null | undefined,
    stageSt: { attached: false, game: false, panel: false } as StageState,
    updateSt: { phase: "idle", current: "0.1.0", version: null, notes: null, downloaded: 0, total: null, message: null, url: null, last_checked: null } as UpdateState,
    updateCheckPatch: { phase: "up_to_date" } as Partial<UpdateState>,
    hearthInvs: [] as HearthInvite[],
    hearthEula: false,
    hearthHeadMissing: null as { author: string; head: number; previous: number | null } | null,
    hearthBestEffort: null as { acks: number; members: number; needed: number } | null,
    /** Le faux service part avec Hearth activé (le vrai réglage est coupé par défaut) ; `hearthSetEnabled` le change. */
    hearthOn: true,
    hearthN: 0,
    current: null as string | null,
    // --- mods en mémoire ---
    picked: opts.pickedFiles ?? [],
    pickedFolder: null as string | null,
    step: 0,
    timer: null as ReturnType<typeof setInterval> | null,
  };
}
