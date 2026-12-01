// Contexte de base du faux service : état partagé, abonnements aux événements, comptes, instances, amis.
import { createFakeState } from "./state";
import type { AccountInfo, AccountsState, BrowseProgressEvent, FixProgressEvent, HostGuest, HostState, Invite, JoinAnswer, JoinRequest, ImportWarningEvent, ImportProgressEvent, ImportDeferredEvent, LaunchLogEvent, FriendRequest, FriendWithPresence, Instance, LaunchState, PresenceEvent, UnknownModsEvent, Profile, StageFallback, StageState, TransferProgress, TunnelStateEvent, Unsubscribe, UpdateState, HearthCard, HearthHandover, HearthHostPrompt, HearthInvite, HearthRamWarning } from "../types";
import { makeArt } from "./fakeArt";
import { NOW, hex } from "./samples";
import type { FakeControls, FakeOptions } from "./options";

export function createCoreContext(opts: FakeOptions) {
  const box = createFakeState(opts);
  const tickMs = opts.tickMs ?? 250;
  const loginDelayMs = opts.loginDelayMs ?? 1200;
  const MS_ACCOUNTS: Array<{ name: string; uuid: string }> = [
    { name: "Steve", uuid: "8667ba71-b85a-4004-af54-457a9734eed7" },
    { name: "Alex", uuid: "ec561538-f3fd-461d-aff5-086b22154bce" },
    { name: "Efe", uuid: "61699b2e-d327-4a01-9f1e-0ea8c3f06bc6" },
  ];
  // Champs que Rust renvoie toujours (voir `Instance` dans bindings.ts), vides par défaut.
  const noExtras = { java_path: null, jvm_args: "", wrapper: "", art: null } satisfies Partial<Instance>;
  const instances: Instance[] = [{
    ...noExtras,
    id: "inst-aeronautics", name: "Create: Aeronautics", minecraft: "1.21.1",
    loader: { loader: "neoforge", version: "21.1.77" }, ram_mb: 6144, mod_count: 94,
  }, {
    ...noExtras,
    id: "inst-atm10", name: "All the Mods 10", minecraft: "1.21.1",
    loader: { loader: "neoforge", version: "21.1.77" }, ram_mb: 8192, mod_count: 420,
    art: makeArt("atm10", "All the Mods 10", "ATM Team", "#2f6fed", "curseforge"),
  }, {
    ...noExtras,
    id: "inst-prominence", name: "Prominence II", minecraft: "1.20.1",
    loader: { loader: "fabric", version: "0.15.11" }, ram_mb: 6144, mod_count: 310,
    art: makeArt("prominence", "Prominence II", "Moosniffer", "#c0392b", "modrinth"),
  }];
  /** Demandes d'ami envoyées en attente de réponse (par code, en minuscules). */
  const sentRequests = new Set<string>();
  const friends: FriendWithPresence[] = [
    { friend: { public_key: hex(1, 64), name: "Alex", trust: "ask", added_at: NOW - 86400 }, presence: "online", in_game: true, last_seen: null },
    { friend: { public_key: hex(2, 64), name: "Noor", trust: "always", added_at: NOW - 172800 }, presence: "offline", in_game: false, last_seen: NOW - 3 * 3600 },
  ];

  const revokeCalls: string[] = [];
  const joinHeld = new Map<string, (a: JoinAnswer) => void>();
  const joinRequestCalls: Array<{ kind: "ask" | "answer"; arg: string; accept?: boolean }> = [];
  const gameCalls: Array<{ kind: "switch" | "join" | "invite" | "close"; arg: string; instanceId?: string }> = [];
  const identityCalls: Array<{ kind: "export" | "import" | "restart"; path?: string; passphrase?: string }> = [];
  const listeners = {
    auth: new Set<(p: Profile | null) => void>(),
    accounts: new Set<(s: AccountsState) => void>(),
    launch: new Set<(s: LaunchState) => void>(),
    transfer: new Set<(p: TransferProgress) => void>(),
    presence: new Set<(e: PresenceEvent) => void>(),
    link: new Set<() => void>(),
    request: new Set<(r: FriendRequest) => void>(),
    requestRemoved: new Set<(e: { public_key: string }) => void>(),
    accepted: new Set<(e: { public_key: string; name: string }) => void>(),
    refused: new Set<(e: { public_key: string }) => void>(),
    expired: new Set<(e: { public_key: string }) => void>(),
    unknown: new Set<(e: UnknownModsEvent) => void>(),
    log: new Set<(e: LaunchLogEvent) => void>(),
    browse: new Set<(e: BrowseProgressEvent) => void>(),
    fix: new Set<(e: FixProgressEvent) => void>(),
    drop: new Set<(p: string[]) => void>(),
    warning: new Set<(e: ImportWarningEvent) => void>(),
    importProgress: new Set<(e: ImportProgressEvent) => void>(),
    importDeferred: new Set<(e: ImportDeferredEvent) => void>(),
    host: new Set<(e: HostState) => void>(),
    invite: new Set<(i: Invite) => void>(),
    invites: new Set<(l: Invite[]) => void>(),
    codeChanged: new Set<(v: void) => void>(),
    joinRequest: new Set<(r: JoinRequest) => void>(),
    joinRequests: new Set<(l: JoinRequest[]) => void>(),
    joinAsks: new Set<(l: string[]) => void>(),
    hostGuests: new Set<(l: HostGuest[]) => void>(),
    update: new Set<(s: UpdateState) => void>(),
    tunnel: new Set<(e: TunnelStateEvent) => void>(),
    hearthState: new Set<(l: HearthCard[]) => void>(),
    hearthInvites: new Set<(l: HearthInvite[]) => void>(),
    hearthHandover: new Set<(e: HearthHandover) => void>(),
    hearthHostPrompt: new Set<(e: HearthHostPrompt) => void>(),
    hearthRamWarning: new Set<(e: HearthRamWarning) => void>(),
    stage: new Set<(s: StageState) => void>(),
    stageFallback: new Set<(f: StageFallback) => void>(),
    stageFullscreen: new Set<(on: boolean) => void>(),
  };
  const stageCalls: FakeControls["stageCalls"] = [];
  const setStage = (patch: Partial<StageState>) => { box.stageSt = { ...box.stageSt, ...patch }; emit(listeners.stage, { ...box.stageSt }); };
  const setGuests = (l: HostGuest[]) => { box.hostGuests = l; emit(listeners.hostGuests, l.map((g) => ({ ...g }))); };
  const setAsks = (l: string[]) => { box.joinAsks = l; emit(listeners.joinAsks, [...l]); };
  const setUpdate = (patch: Partial<UpdateState>) => { box.updateSt = { ...box.updateSt, ...patch }; emit(listeners.update, { ...box.updateSt }); };
  function sub<T>(set: Set<(v: T) => void>, cb: (v: T) => void): Unsubscribe {
    set.add(cb);
    return () => { set.delete(cb); };
  }
  function emit<T>(set: Set<(v: T) => void>, v: T) { set.forEach((cb) => cb(v)); }
  const profileOf = (a: AccountInfo | undefined): Profile | null => (a ? { kind: a.kind, name: a.name, uuid: a.uuid } : null);
  const accountsState = (): AccountsState => ({ accounts: box.accounts.map((a) => ({ ...a })), active: box.active });
  /** Applique un changement de comptes et émet les deux événements (profil actif, liste). */
  const commitAccounts = () => {
    emit(listeners.auth, profileOf(box.accounts.find((a) => a.id === box.active)));
    emit(listeners.accounts, accountsState());
  };
  return { opts, box, tickMs, loginDelayMs, MS_ACCOUNTS, noExtras, instances, sentRequests, friends, revokeCalls, joinHeld, joinRequestCalls, gameCalls, identityCalls, listeners, stageCalls, setStage, setGuests, setAsks, setUpdate, sub, emit, profileOf, accountsState, commitAccounts };
}
export type CoreContext = ReturnType<typeof createCoreContext>;
