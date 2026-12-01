import { listen } from "@tauri-apps/api/event";
import { commands } from "./bindings";
import { HearthLeaveError, type HearthDetail, type Services, type Unsubscribe } from "./types";

// Commandes : fonctions générées depuis Rust (`bindings.ts`, `npm run bindings`), donc noms, arguments et types de retour
// vérifiés par tsc. Une erreur Rust (`Result<T, String>`) rejette la promesse avec le message en français.
// Les événements restent écoutés par leur nom (docs/contrats.md).

/** Les commandes sans valeur de retour résolvent `null` côté Tauri : `Services` les expose en `Promise<void>`. */
async function done(p: Promise<unknown>): Promise<void> {
  await p;
}

/** `hearth_leave` rejette `{ code, message? }` (voir `LeaveError`) ; tout ce qui n'a pas ce format reste une erreur ordinaire. */
export function toLeaveError(e: unknown): Error {
  if (e && typeof e === "object" && "code" in e) {
    const { code, message } = e as { code: unknown; message?: unknown };
    if (code === "last_member" || code === "unreachable" || code === "outbox_pending" || code === "orphan_pending") return new HearthLeaveError(code);
    if (code === "other") return new HearthLeaveError("other", typeof message === "string" ? message : undefined);
  }
  return new HearthLeaveError("other", typeof e === "string" ? e : e instanceof Error ? e.message : undefined);
}

function on<T>(event: string, cb: (p: T) => void): Unsubscribe {
  let off: (() => void) | null = null;
  let cancelled = false;
  void listen<T>(event, (e) => cb(e.payload)).then((fn) => {
    if (cancelled) fn();
    else off = fn;
  });
  return () => {
    cancelled = true;
    off?.();
  };
}

export function createTauriServices(): Services {
  return {
    authStatus: () => commands.authStatus(),
    authBeginLogin: () => commands.authBeginLogin(),
    authPollLogin: () => commands.authPollLogin(),
    authCancelLogin: () => commands.authCancelLogin(),
    authLogout: () => done(commands.authLogout()),
    authOfflineLogin: (name) => commands.authOfflineLogin(name),
    offlineAvailable: async () => true,
    authAccounts: () => commands.authAccounts(),
    authSwitch: (id) => commands.authSwitch(id),
    authSkinHead: (uuid) => commands.authSkinHead(uuid),
    skinHeadByName: (name) => commands.skinHeadByName(name),
    authRemove: (id) => done(commands.authRemove(id)),

    instancesList: () => commands.instancesList(),
    instancesCreate: (i) => commands.instancesCreate(i.name, i.minecraft, i.loader, i.ram_mb),
    instancesImportMrpack: (path, t) =>
      commands.instancesImportMrpack(path, t?.name ?? null, t?.minecraft ?? null, t?.loader ?? null, t?.ram_mb ?? null),
    launcherImportScan: (path) => commands.launcherImportScan(path ?? null),
    launcherImportRun: (path, launcher, o) => commands.launcherImportRun(path, launcher, o?.name ?? null, o?.ram_mb ?? null),
    instancesLaunch: (id) => done(commands.instancesLaunch(id)),
    instancesKill: (id) => done(commands.instancesKill(id)),
    instancesDelete: (id) => done(commands.instancesDelete(id)),
    instancesUpdate: (id, p) =>
      commands.instancesUpdate(id, p.name ?? null, p.ram_mb ?? null, p.java_path ?? null, p.jvm_args ?? null, p.wrapper ?? null),
    instancesOpenFolder: (id) => done(commands.instancesOpenFolder(id)),
    instancesLogs: (id) => commands.instancesLogs(id),
    instancesArtImage: (instanceId, file, maxPx) => commands.instancesArtImage(instanceId, file, maxPx ?? null),
    instancesArtSet: (instanceId, path, role) => commands.instancesArtSet(instanceId, path, role),
    instancesArtLookup: (instanceId, auto) => commands.instancesArtLookup(instanceId, auto ?? false),
    minecraftVersions: () => commands.minecraftVersions(),

    netTest: () => commands.netTest(),
    cacheSize: () => commands.cacheSize(),
    cacheClear: () => commands.cacheClear(),
    friendMyCode: () => commands.friendMyCode(),
    friendMyLink: () => commands.friendMyLink(),
    friendTakePendingLink: () => commands.friendTakePendingLink(),
    friendRegenerateCode: () => commands.friendRegenerateCode(),
    friendList: () => commands.friendList(),
    friendSendRequest: (code) => commands.friendSendRequest(code),
    friendCancelRequest: (code) => done(commands.friendCancelRequest(code)),
    friendRefreshFromCode: (code) => commands.friendRefreshFromCode(code),
    friendRequests: (q) => commands.friendRequests(q.offset, q.limit, q.query ?? null),
    friendAccept: (publicKey) => done(commands.friendAccept(publicKey)),
    friendRefuse: (publicKey) => done(commands.friendRefuse(publicKey)),
    friendRefuseAll: () => commands.friendRefuseAll(),
    friendRemove: (publicKey) => done(commands.friendRemove(publicKey)),
    friendSetTrust: (publicKey, trust) => done(commands.friendSetTrust(publicKey, trust)),
    friendInvite: (publicKey) => done(commands.friendInvite(publicKey)),
    friendInvites: () => commands.friendInvites(),
    friendInviteDismiss: (id) => done(commands.friendInviteDismiss(id)),
    friendJoinRequest: (publicKey) => commands.friendJoinRequest(publicKey),
    friendJoinRequestAnswer: (publicKey, accept) => done(commands.friendJoinRequestAnswer(publicKey, accept)),
    friendJoinRequests: () => commands.friendJoinRequests(),
    friendJoinAsks: () => commands.friendJoinAsks(),
    hostGuests: () => commands.hostGuests(),
    hostGuestRevoke: (publicKey) => done(commands.hostGuestRevoke(publicKey)),
    gameSwitch: (instanceId) => done(commands.gameSwitch(instanceId)),
    gameCurrent: () => commands.gameCurrent(),
    gameClose: () => done(commands.gameClose()),
    gameJoinFriend: (publicKey, instanceId) => done(commands.gameJoinFriend(publicKey, instanceId ?? null)),

    joinPlan: (friendPublicKey) => commands.joinPlan(friendPublicKey),
    joinStart: (friendPublicKey, manifestHash, acceptUnknown, ramMb) =>
      done(commands.joinStart(friendPublicKey, ramMb || null, manifestHash, acceptUnknown)),
    joinPlay: (friendPublicKey, instanceId) => done(commands.joinPlay(friendPublicKey, instanceId)),
    joinPause: () => done(commands.joinPause()),
    joinResume: () => done(commands.joinResume()),
    joinCancel: () => done(commands.joinCancel()),

    identityExport: (path, passphrase) => commands.identityExport(path, passphrase),
    identityImport: (path, passphrase) => commands.identityImport(path, passphrase),
    identityRestart: () => done(commands.identityRestart()),
    settingsGet: () => commands.settingsGet(),
    systemRamMb: () => commands.systemRamMb(),
    settingsSet: (settings) => commands.settingsSet(settings),

    browseSearch: (query) => commands.browseSearch(query),
    browseVersions: (source, id, kind, minecraft, loader) =>
      commands.browseVersions(source, id, kind, minecraft ?? null, loader ?? null),
    browseInstall: (input) => commands.browseInstall(input),
    browseCheck: (source, id, kind, instanceId, versionId) =>
      commands.browseCheck(source, id, kind, instanceId, versionId ?? null),
    modsList: (instanceId) => commands.modsList(instanceId),
    modsIcon: (instanceId, file) => commands.modsIcon(instanceId, file),
    modsCheck: (instanceId) => commands.modsCheck(instanceId),
    instancesDescription: (instanceId) => commands.instancesDescription(instanceId),
    modsToggle: (instanceId, file, enabled) => done(commands.modsToggle(instanceId, file, enabled)),
    modsFixPlan: (instanceId) => commands.modsFixPlan(instanceId),
    modsFixApply: (instanceId, planId, actionIds) => commands.modsFixApply(instanceId, planId, actionIds),
    modsFixUndo: (instanceId, backupId) => commands.modsFixUndo(instanceId, backupId),
    modpackUpdateCheck: (instanceId) => commands.modpackUpdateCheck(instanceId),
    modpackUpdateApply: (instanceId, versionId) => commands.modpackUpdateApply(instanceId, versionId),
    modpackUpdateUndo: (instanceId, backupId) => commands.modpackUpdateUndo(instanceId, backupId),
    modpackVersions: (instanceId) => commands.modpackVersions(instanceId),
    modsRemove: (instanceId, file) => done(commands.modsRemove(instanceId, file)),
    modsAdd: (instanceId, path) => commands.modsAdd(instanceId, path),
    packsList: (instanceId, kind) => commands.packsList(instanceId, kind),
    packsAdd: (instanceId, kind, path) => commands.packsAdd(instanceId, kind, path),
    packsRemove: (instanceId, kind, file) => done(commands.packsRemove(instanceId, kind, file)),
    pickFiles: async ({ extensions, multiple }) => {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const r = await open({ multiple: !!multiple, directory: false, filters: [{ name: "Fichiers", extensions }] });
      return r == null ? [] : Array.isArray(r) ? r : [r];
    },

    pickSavePath: async ({ defaultName, extension }) => {
      const { save } = await import("@tauri-apps/plugin-dialog");
      return save({ defaultPath: defaultName, filters: [{ name: "Sauvegarde d'identité", extensions: [extension] }] });
    },

    pickFolder: async () => {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const r = await open({ multiple: false, directory: true });
      return typeof r === "string" ? r : null;
    },

    onAuthState: (cb) => on("auth://state", cb),
    onAccountsState: (cb) => on("auth://accounts", cb),
    onLaunchState: (cb) => on("launch://state", cb),
    onLaunchLog: (cb) => on("launch://log", cb),
    onImportWarning: (cb) => on("import://warning", cb),
    onImportProgress: (cb) => on("import://progress", cb),
    onImportDeferred: (cb) => on("import://deferred", cb),
    hostState: () => commands.hostState(),
    onHostState: (cb) => on("host://state", cb),
    onTransferProgress: (cb) => on("transfer://progress", cb),
    onFriendPresence: (cb) => on("friend://presence", cb),
    onFriendLink: (cb) => on<null>("friend://link", () => cb()),
    onFriendRequest: (cb) => on("friend://request", cb),
    onFriendRequestRemoved: (cb) => on("friend://request_removed", cb),
    onFriendAccepted: (cb) => on("friend://accepted", cb),
    onFriendRefused: (cb) => on("friend://refused", cb),
    onFriendRequestExpired: (cb) => on("friend://request_expired", cb),
    onFriendInvite: (cb) => on("friend://invite", cb),
    onFriendInvites: (cb) => on("friend://invites", cb),
    onFriendCodeChanged: (cb) => on("friend://code_changed", () => cb()),
    onFriendJoinRequest: (cb) => on("friend://join_request", cb),
    onFriendJoinRequests: (cb) => on("friend://join_requests", cb),
    onFriendJoinAsks: (cb) => on("friend://join_asks", cb),
    onHostGuests: (cb) => on("host://guests", cb),
    hearthList: () => commands.hearthList(),
    // Champs à valeurs fixes resserrés dans `types.ts` (Rust les envoie en `String`).
    hearthDetail: (id) => commands.hearthDetail(id) as Promise<HearthDetail>,
    hearthWorlds: (instanceId) => commands.hearthWorlds(instanceId),
    hearthCreate: (i) => commands.hearthCreate(i.name, i.instanceId, i.world, i.members),
    hearthInvites: () => commands.hearthInvites(),
    hearthInviteAccept: (id) => done(commands.hearthInviteAccept(id)),
    hearthInviteDismiss: (id) => done(commands.hearthInviteDismiss(id)),
    hearthPlay: (id) => done(commands.hearthPlay(id)),
    hearthConfirmHost: (id) => done(commands.hearthConfirmHost(id)),
    hearthStop: (id) => done(commands.hearthStop(id)),
    hearthPlayFromPrevious: (id) => done(commands.hearthPlayFromPrevious(id)),
    hearthPlayFromVersion: (id, versionId) => done(commands.hearthPlayFromVersion(id, versionId)),
    hearthExportSolo: (id, versionId) => commands.hearthExportSolo(id, versionId ?? null),
    hearthUncleanChoice: (id, choice) => done(commands.hearthUncleanChoice(id, choice)),
    hearthSetInstance: (id, instanceId) => done(commands.hearthSetInstance(id, instanceId)),
    hearthPackLinkLocal: (id) => commands.hearthPackLinkLocal(id),
    hearthPackPlan: (id) => commands.hearthPackPlan(id),
    hearthPackInstall: (id, from, manifestHash, acceptUnknown) => done(commands.hearthPackInstall(id, from, manifestHash, acceptUnknown)),
    hearthAddMember: (id, publicKey) => done(commands.hearthAddMember(id, publicKey)),
    hearthRemoveMember: (id, publicKey) => done(commands.hearthRemoveMember(id, publicKey)),
    hearthLeave: (id, force) => done(commands.hearthLeave(id, force ?? false)).catch((e: unknown) => { throw toLeaveError(e); }),
    hearthForget: (id) => done(commands.hearthForget(id)),
    hearthVote: (id, proposalId) => done(commands.hearthVote(id, proposalId)),
    hearthContinueWithout: (id, publicKey) => done(commands.hearthContinueWithout(id, publicKey)),
    hearthPackUpdate: (id, instanceId) => done(commands.hearthPackUpdate(id, instanceId)),
    hearthRestore: (id, versionId) => done(commands.hearthRestore(id, versionId)),
    hearthResolveFork: (id, versionId) => done(commands.hearthResolveFork(id, versionId)),
    hearthOrphanPublish: (id, orphanId) => done(commands.hearthOrphanPublish(id, orphanId)),
    hearthOrphanDiscard: (id, orphanId) => done(commands.hearthOrphanDiscard(id, orphanId)),
    hearthSetBackground: (id, on) => done(commands.hearthSetBackground(id, on)),
    hearthEula: () => commands.hearthEula(),
    hearthEulaAccept: () => commands.hearthEulaAccept(),
    hearthEnabled: () => commands.hearthEnabled(),
    hearthSetEnabled: (enabled) => commands.hearthSetEnabled(enabled),
    onHearthState: (cb) => on("hearth://state", cb),
    onHearthInvites: (cb) => on("hearth://invites", cb),
    onHearthHandover: (cb) => on("hearth://handover", cb),
    onHearthHostPrompt: (cb) => on("hearth://host_prompt", cb),
    onHearthRamWarning: (cb) => on("hearth://ram_warning", cb),
    onUnknownMods: (cb) => on("transfer://unknown_mods", cb),
    onTransferErrorDetails: (cb) => on("transfer://error_details", cb),
    updateState: () => commands.updateState(),
    updateCheck: () => commands.updateCheck(),
    updateDownload: () => commands.updateDownload(),
    updateInstall: () => done(commands.updateInstall()),
    onUpdateState: (cb) => on("update://state", cb),
    onTunnelState: (cb) => on("tunnel://state", cb),
    onBrowseProgress: (cb) => on("browse://progress", cb),
    onModsFixProgress: (cb) => on("mods-fix://progress", cb),
    stageSupported: () => commands.stageSupported(),
    stageRetry: () => commands.stageRetry(),
    stageState: () => commands.stageState(),
    stageView: (game) => done(commands.stageView(game)),
    stagePanel: (open) => done(commands.stagePanel(open)),
    stageLayout: (l) => done(commands.stageLayout(l.x, l.y, l.w, l.h, l.panel_w)),
    setFullscreen: async (on) => {
      const { getCurrentWindow } = await import("@tauri-apps/api/window");
      await getCurrentWindow().setFullscreen(on);
    },
    onStageState: (cb) => on("stage://state", cb),
    onStageFallback: (cb) => on("stage://fallback", cb),
    onStageFullscreen: (cb) => on("stage://fullscreen", cb),
    onFilesDropped: (cb) => {
      let off: (() => void) | null = null;
      let cancelled = false;
      void import("@tauri-apps/api/webview").then(({ getCurrentWebview }) =>
        getCurrentWebview().onDragDropEvent((e) => {
          if (e.payload.type === "drop") cb(e.payload.paths);
        }),
      ).then((fn) => { if (cancelled) fn(); else off = fn; }).catch(() => {});
      return () => { cancelled = true; off?.(); };
    },
  };
}
