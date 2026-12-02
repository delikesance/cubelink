// Options et commandes de test du faux service, constantes simulées.
import type { AccountInfo, ModpackUpdate, ModpackVersion, DetectedInstance, HostGuest, HostState, Invite, JoinAnswer, JoinRequest, StageState, TunnelStateEvent, UpdateState, HearthCard, HearthDetail, HearthHandover, HearthHostPrompt, HearthInvite, HearthRamWarning } from "../types";

export interface FakeOptions {
  /** Durée d'un pas de simulation (transfert, lancement). 0 = aucune minuterie. */
  tickMs?: number;
  /** Instance locale qui a déjà le modpack des groupes (`hearthPackLinkLocal` la lie) ; absente : aucune. */
  hearthLocalPack?: string;
  /** Délai de validation du faux login. */
  loginDelayMs?: number;
  /** Nombre de demandes d'amis initiales. */
  requestCount?: number;
  /** Valeur renvoyée par pickFiles (configurable aussi via setPickedFiles). */
  pickedFiles?: string[];
  /** Instances « trouvées » chez les autres lanceurs (défaut : un Prism, un CurseForge, un Modrinth et un loader non géré). `[]` : rien de détecté. */
  detectedInstances?: DetectedInstance[];
  /** Instances que `launcherImportScan` ne renvoie qu'avec un chemin choisi à la main. */
  manualInstances?: DetectedInstance[];
  /** Comptes présents au départ (le premier est actif). Vide par défaut : écran Connexion. */
  accounts?: AccountInfo[];
  /** Réponse de `stageSupported` (zone de jeu intégrée). Faux par défaut : comme dans un navigateur. */
  stageSupported?: boolean;
  /** Taille du faux cache de mods, en octets (12,4 Go par défaut). */
  cacheBytes?: number;
  /** Espace libre simulé (octets) pour l'avertissement disque de `joinPlan` ; absent = mesure impossible, pas d'avertissement. */
  freeDiskBytes?: number;
}

/** Commandes de test exposées par le faux service. */
export interface FakeControls {
  setPickedFiles(paths: string[]): void;
  /** Test : chemin renvoyé par pickSavePath (`null` : le sélecteur est annulé). Défaut : un chemin fictif. */
  setSavePath(path: string | null): void;
  /** Test : sauvegardes d'identité demandées (`export`/`import` avec leurs arguments) et redémarrages. */
  readonly identityCalls: Array<{ kind: "export" | "import" | "restart"; path?: string; passphrase?: string }>;
  /** Valeur renvoyée par pickFolder (null : le sélecteur est annulé). */
  setPickedFolder(path: string | null): void;
  /** Simule un glisser-déposer natif de fichiers sur la fenêtre. */
  dropFiles(paths: string[]): void;
  /** Test : émet un événement host://state. */
  emitHostState(e: HostState): void;
  /** Test : une demande reçue expire (retirée sans décision) : friend://request_removed. */
  expireRequest(publicKey: string): void;
  /** Test : la demande envoyée avec ce code reçoit une réponse (friend://accepted, friend://refused ou friend://request_expired). Sans effet si elle a été annulée. */
  answerSentRequest(code: string, answer: "accepted" | "refused" | "expired", name?: string): void;
  /** Test : un lien ami est ouvert depuis le système (`pending: true` : au démarrage, repris au montage ; sinon événement friend://link). */
  openFriendLink(link: string, opts?: { pending?: boolean }): void;
  /** Test : reçoit une invitation (friend://invite + friend://invites). */
  emitInvite(i: Partial<Invite> & { public_key: string }): Invite;
  /** Test : un ami demande à rejoindre ma partie (friend://join_request + friend://join_requests). */
  emitJoinRequest(p: Partial<JoinRequest> & { public_key: string }): JoinRequest;
  /** Test : réponse de l'hôte à `friendJoinRequest` ; `"hold"` la laisse en attente jusqu'à `resolveJoinRequest`. Défaut `"accepted"`. */
  setJoinAnswer(a: JoinAnswer | "hold"): void;
  /** Test : résout la demande en attente (`"hold"`) envoyée à cet ami. */
  resolveJoinRequest(publicKey: string, a: JoinAnswer): void;
  /** Test : remplace la liste des invités de mon monde (host://guests). */
  setHostGuests(guests: HostGuest[]): void;
  /** Test : appels de `hostGuestRevoke` (clés retirées). */
  readonly revokeCalls: string[];
  /** Test : demandes envoyées (`ask`) et décisions prises (`answer`). */
  readonly joinRequestCalls: Array<{ kind: "ask" | "answer"; arg: string; accept?: boolean }>;
  /** Test : appels de commandes de jeu enregistrés (switch, join, invite). */
  readonly gameCalls: Array<{ kind: "switch" | "join" | "invite" | "close"; arg: string; instanceId?: string }>;
  /** Test : émet tunnel://state (charge utile brute, comme Rust). */
  emitTunnelState(e: TunnelStateEvent): void;
  /** Test : fusionne `patch` dans l'état de mise à jour et émet update://state (ex. available, downloading, ready). */
  emitUpdateState(patch: Partial<UpdateState>): void;
  /** Test : état (fusionné) auquel aboutit la prochaine updateCheck ; par défaut up_to_date. */
  setUpdateCheckResult(patch: Partial<UpdateState>): void;
  /** Test : ajoute un serveur de groupe (état « idle » par défaut) et émet hearth://state. */
  seedHearth(g: Partial<HearthCard> & { id: string; name: string }, detail?: Partial<Omit<HearthDetail, "card">>): HearthCard;
  /** Test : fusionne `patch` dans la carte d'un groupe et émet hearth://state. */
  setHearthCard(id: string, patch: Partial<HearthCard>): void;
  /** Test : fusionne `patch` dans la page d'un groupe (membres, versions, propositions, bannière, fourche, réglages). */
  setHearthDetail(id: string, patch: Partial<Omit<HearthDetail, "card">>): void;
  /** Test : reçoit une invitation de groupe (hearth://invites). */
  emitHearthInvite(i: Partial<HearthInvite> & { group_id: string }): HearthInvite;
  /** Test : émet hearth://handover. */
  emitHearthHandover(e: HearthHandover): void;
  /** Test : émet hearth://host_prompt. */
  emitHearthHostPrompt(e: HearthHostPrompt): void;
  /** Test : émet hearth://ram_warning. */
  emitHearthRamWarning(e: HearthRamWarning): void;
  /** Test : le contrat d'utilisation de Minecraft est déjà accepté (ou non). Défaut : non. */
  setHearthEula(accepted: boolean): void;
  /** Test : la dernière version n'a de contenu chez personne : `hearthPlay` rejette avec `head_unavailable` jusqu'à `hearthPlayFromPrevious`. `previous: null` : aucune version complète. */
  setHearthHeadUnavailable(info: { author: string; head: number; previous: number | null } | null): void;
  /** Test : mise à jour de modpack que `modpackUpdateCheck` renverra pour cette instance (`"offline"` : la détection échoue). */
  setPackUpdate(instanceId: string, u: ModpackUpdate | null | "offline"): void;
  /** Test : versions que `modpackVersions` renverra pour cette instance (`"offline"` : la requête échoue). `modpackUpdateApply` y déplace la marque `installed`. */
  setPackVersions(instanceId: string, list: ModpackVersion[] | "offline"): void;
  /** Test : appels `modpackUpdateApply` / `modpackUpdateUndo`, dans l'ordre. */
  readonly packUpdateCalls: Array<{ kind: "apply" | "undo"; args: string[] }>;
  /** Test : héberger sans la majorité du groupe demande une confirmation : `hearthPlay` rejette avec `confirm_host|best_effort|…` (état `idle`) tant que `hearthConfirmHost` n'a pas été appelé. L'état `blocked` demande toujours `confirm_host|alone|…`. */
  setHearthBestEffort(info: { acks: number; members: number; needed: number } | null): void;
  /** Test : commandes Hearth reçues, dans l'ordre (nom sans préfixe `hearth`, arguments). */
  readonly hearthCalls: Array<{ kind: string; args: unknown[] }>;
  /** Test : fusionne `patch` dans l'état de la zone de jeu et émet stage://state. */
  emitStageState(patch: Partial<StageState>): void;
  /** Test : émet stage://fallback (charge utile brute, comme Rust). */
  emitStageFallback(f: unknown): void;
  /** Test : émet stage://fullscreen. */
  emitStageFullscreen(on: boolean): void;
  /** Test : appels enregistrés de stageView, stagePanel, stageLayout et setFullscreen, dans l'ordre. */
  readonly stageCalls: Array<{ cmd: "view" | "panel" | "layout" | "fullscreen" | "retry"; arg?: unknown }>;
}

/** Clé publique renvoyée par les sauvegardes d'identité simulées. */
export const FAKE_IDENTITY_KEY = "ab".repeat(32);
/** Phrase de passe que `identityImport` simulé refuse (« phrase incorrecte »). */
export const WRONG_PASSPHRASE = "mauvaise phrase";

/** Hash du manifeste simulé, renvoyé par `joinPlan` et exigé par `joinStart`. */
export const FAKE_MANIFEST_HASH = "f".repeat(64);
