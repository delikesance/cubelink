// Types des données échangées avec Rust. La plupart sont générés depuis Rust dans `bindings.ts` (`npm run bindings`) :
// ne pas les redéfinir ici, les réexporter. Restent écrits à la main : les entrées propres à `Services`, les charges
// utiles d'événements construites en JSON libre côté Rust, et quelques précisions (unions de chaînes) sur des champs
// que Rust garde en `String`.

import type * as B from "./bindings";

/** Échec de `hearthLeave` : `code` dit quoi proposer (voir `LeaveError` côté Rust). Rien n'est supprimé dans aucun de ces cas. */
export class HearthLeaveError extends Error {
  constructor(readonly code: B.LeaveError["code"], message?: string) {
    super(message ?? (code === "last_member"
      ? "Tu es le dernier membre de ce groupe : le quitter effacerait la seule copie du monde."
      : code === "unreachable"
        ? "Personne du groupe n'a pu être joint : ton départ n'a pas pu leur être annoncé."
        : code === "outbox_pending"
          ? "Ta dernière partie n'a pas encore été envoyée aux autres membres."
          : code === "orphan_pending"
            ? "Une partie non publiée est gardée de côté sur ce PC : la quitter la supprimerait."
            : "Une erreur est survenue."));
    this.name = "HearthLeaveError";
  }
}

// Les structures que serde lit et écrit différemment (champ `serde(default)`, `Option`) existent en deux variantes
// générées : `_Serialize` (ce que Rust renvoie, tous les champs présents) et `_Deserialize` (ce que Rust accepte).
// Le front reçoit la première et envoie la seconde.
export type {
  AccountInfo, AccountKind, BrowseKind, BrowseSource, BrowseVersion, FixFailure, Friend, FriendCode, FriendRequest,
  Launcher, LaunchPhase, Loader, LoaderSpec, ModEntry, PackEntry, Presence, Profile, StageState, TransferPhase, TrustLevel, UpdatePhase,
  VerifyCode, VersionVerdict,
} from "./bindings";
import type {
  BrowseKind, BrowseSource, BrowseVersion, FriendCode, FriendRequest, Launcher, LoaderSpec, ModEntry, PackEntry, Presence, Profile, StageState,
  TrustLevel, VerifyCode,
} from "./bindings";

/** Sorte de pack d'une instance : dossier `resourcepacks` ou `shaderpacks`. */
export type PackKind = "resourcepack" | "shader";

export type AccountsState = B.AccountsState_Serialize;
/** Instance trouvée chez Prism, la CurseForge App ou la Modrinth App. `unsupported` : raison du refus (loader inconnu). */
export type DetectedInstance = B.DetectedInstance_Serialize;
export type BrowseHit = B.BrowseHit_Serialize;
export type BrowseInstallResult = B.BrowseInstallResult_Serialize;
export type BrowsePage = B.BrowsePage_Serialize;
export type ContentCheck = B.ContentCheck_Serialize;
/** `kind` : "install", "update", "enable" ou "disable" ; `source` : "modrinth" ou "curseforge". */
export type FixAction = B.FixAction_Serialize;
export type FixPlan = B.FixPlan_Serialize;
export type FixResult = B.FixResult_Serialize;
export type FixUnresolved = B.FixUnresolved_Serialize;
export type FriendWithPresence = B.FriendWithPresence_Serialize;
export type HostState = B.HostState_Serialize;
export type Instance = B.Instance_Serialize;
/** Illustration d'une instance. `source` : "curseforge", "modrinth" ou "custom". */
export type InstanceArt = B.InstanceArt_Serialize;
export type PackOrigin = B.PackOrigin;
/** Mise à jour proposée pour un modpack installé depuis Modrinth. */
export type ModpackUpdate = B.ModpackUpdate;
export type ModpackVersion = B.ModpackVersion;
/** Résumé d'une mise à jour appliquée : `kept` = fichiers du joueur gardés, `backup_id` pour l'annuler. */
export type ModpackUpdateResult = B.ModpackUpdateResult;
export type Invite = B.Invite_Serialize;
export type JoinPlan = B.JoinPlan_Serialize;
export type JoinWarning = B.JoinWarning;
export type Manifest = B.Manifest_Serialize;
export type ManifestFile = B.ManifestFile_Serialize;
export type ModCheck = B.ModCheck_Serialize;
/** `kind` : "missing_dep", "incompatible", "wrong_minecraft", "wrong_loader" ou "duplicate" ; `severity` : "error" ou "warning". */
export type ModIssue = B.ModIssue_Serialize;
export type NetTest = B.NetTest;
export type Settings = B.Settings_Serialize;
export type TransferProgress = B.TransferProgress_Serialize;
export type UpdateState = B.UpdateState_Serialize;

/** Recherche dans le catalogue. `sort` : "relevance", "downloads" ou "updated". */
export type BrowseQuery = B.BrowseQuery_Deserialize;
/** `ram_mb` (modpack) : RAM de la nouvelle instance, 0 ou absent = « Par défaut ». */
export type BrowseInstallInput = B.BrowseInstallInput_Deserialize;

export type Sha256Hex = string;

/** Champs modifiables d'une instance (instances_update). */
/** Champ absent = inchangé. `java_path` : chaîne vide = effacer (retour au Java automatique) ; jamais `null`, que le backend lit comme « inchangé ». */
export interface InstancePatch { name?: string; ram_mb?: number; java_path?: string; jvm_args?: string; wrapper?: string }
/** Demande à rejoindre reçue d'un ami (hôte), en attente de sa décision. Timestamps en secondes Unix. */
export type JoinRequest = B.JoinRequest;
/** Un invité vu par l'hôte (`hostGuests`, événement `host://guests`). */
export type HostGuest = B.HostGuest_Serialize;
/** Réponse de l'hôte à ma demande à rejoindre. */
export type JoinAnswer = B.JoinAnswer;

// Entrées / sorties de commandes
export type DeviceCode = B.DeviceCodeInfo;
/** `ram_mb` : 0 ou absent = « Par défaut » (valeur globale des paramètres). */
export interface ImportTarget { name?: string; minecraft?: string; loader?: LoaderSpec; ram_mb?: number }
export interface CreateInstanceInput { name: string; minecraft: string; loader: LoaderSpec; ram_mb: number }
export interface FriendRequestsQuery { offset: number; limit: number; query?: string }
export type FriendRequestsPage = B.RequestsPage;


// Événements
export type LaunchStateName = B.LaunchPhase;
export type LaunchState = B.LaunchStateEvent_Serialize;

/** Liaison du tunnel invité : `closed` = le tunnel vient d'être fermé (fin de partie, remplacement) ; `lost` est terminal. */
export type TunnelLink = "ok" | "reconnecting" | "lost" | "closed";
/** Charge utile de tunnel://state (construite en JSON côté Rust) ; `friend_public_key` : l'hôte, absent pour `closed`. */
export interface TunnelStateEvent { state: TunnelLink; friend_public_key?: string }
/** `in_game` : un jeu tourne chez l'ami (faux hors ligne et pour un ami d'une ancienne version). */
export interface PresenceEvent { public_key: string; presence: Presence; in_game: boolean }

/** Événement transfer://unknown_mods : mods reçus mais absents des catalogues. */
export interface UnknownModsEvent { instance_id: string; unknown_mods: string[] }

/** Événement transfer://error_details : échec d'une étape d'installation invitée (avant la phase `failed`). */
export interface TransferErrorDetails { step: string; message: string; details: string; log_file: string }

/** Événement launch://log : une ligne de sortie du jeu. */
export interface LaunchLogEvent { id: string; line: string }

/** Événement import://warning : mods introuvables lors d'un import. */
export interface ImportWarningEvent { missing: string[] }

/** Événement import://progress : étape de la préparation du jeu qui suit une création ou un import (Java, assets, loader). */
export interface ImportProgressEvent { message: string }
/** Événement import://deferred : l'instance est créée, mais la préparation du jeu a échoué (réseau, Java) ; elle reprendra au premier lancement. */
export interface ImportDeferredEvent { instance_id: string; message: string }

export interface FixProgressEvent { done: number; total: number; label: string }
export interface BrowseProgressEvent { done: number; total: number; label: string }
/** Événement `stage://fallback` : le jeu n'a pas pu être affiché dans la fenêtre de Cubelink, il a gardé la sienne. */
export interface StageFallback {
  /** Identifiant technique de la raison (journal `stage.log`), jamais montré au joueur. */
  reason: string;
  /** Trop d'échecs de suite : le jeu s'ouvrira dans sa propre fenêtre jusqu'à ce que le joueur clique « Réessayer dans Cubelink » (`stage_retry`) ou redémarre Cubelink. */
  session_off: boolean;
}
/** Rectangle de la zone de jeu et largeur du panneau, en pixels physiques (origine : coin haut-gauche de la zone cliente). */
export interface StageLayout { x: number; y: number; w: number; h: number; panel_w: number }

/** Réglages facultatifs de `launcherImportRun`. */
export interface LauncherImportOptions { name?: string; ram_mb?: number }
export interface PickFilesOptions { extensions: string[]; multiple?: boolean }
export interface PickSavePathOptions { defaultName: string; extension: string }

export type Unsubscribe = () => void;

/** Une méthode par commande (rejet = message d'erreur en français), un abonnement par événement. */

// ---------------------------------------------------------------------------
// Serveurs de groupe (Hearth) : types générés depuis core/src/types.rs, voir docs/contrats.md.
// ---------------------------------------------------------------------------

export type HearthStateKind = B.HearthStateKind;
export type HearthMemberLite = B.HearthMemberLite;
/** Plan de réception du modpack d'un groupe : le membre en ligne qui le fournit et ce qui sera reçu. */
export type HearthPackPlan = B.HearthPackPlan_Serialize;
export type HearthUnclean = B.HearthUnclean_Serialize;
export type HearthCard = B.HearthCard_Serialize;
export type HearthInvite = B.HearthInvite;
export type HearthWorld = B.HearthWorld;
// Champs `String` côté Rust, à valeurs fixes : le front les resserre (voir `core/src/types.rs`).
export type HearthMember = Omit<B.HearthMember_Serialize, "sync"> & { sync: "ok" | "behind" | "unknown" };
export type HearthVersion = Omit<B.HearthVersion, "kind"> & { kind: "session" | "checkpoint" | "restore" };
export type HearthProposal = Omit<B.HearthProposal_Serialize, "kind"> & {
  kind: "continue_without" | "add_member" | "remove_member" | "pack_update" | "set_governance" | "leave";
};
export type HearthBlocker = B.HearthBlocker;
export type HearthExport = B.HearthExport;
export type HearthBranch = B.HearthBranch;
export type HearthSettings = B.HearthSettings_Serialize;
export type HearthDetail = Omit<B.HearthDetail_Serialize, "members" | "versions" | "proposals"> & {
  members: HearthMember[];
  versions: HearthVersion[];
  proposals: HearthProposal[];
};
export type HearthEula = B.HearthEula;

// Charges d'événements (typées à la main).
export interface HearthHandover { group_id: string; name: string; from_name: string }
export interface HearthHostPrompt { group_id: string; name: string; players: number }
export interface HearthRamWarning { group_id: string; name: string; message: string }

export interface HearthCreateInput {
  name: string;
  instanceId: string;
  /** Nom du monde existant de l'instance ; null : nouveau monde. */
  world: string | null;
  /** Clés publiques des amis invités. */
  members: string[];
}

/** Choix après une partie mal terminée : attendre l'hôte, reprendre au point de reprise ou à la dernière version. */
export type HearthUncleanChoice = "wait" | "checkpoint" | "last";

/** Erreur renvoyée par `hearthPlay` tant que le contrat d'utilisation de Minecraft n'est pas accepté. */
export const HEARTH_EULA_REQUIRED = "eula_required";

/**
 * Préfixe de l'erreur de `hearthPlay` quand la dernière version est connue mais que personne de joignable n'en a le contenu.
 * Format : `head_unavailable|<n° de la tête>|<n° de la dernière version complète, ou vide>|<nom de l'auteur>`.
 */
export const HEARTH_HEAD_UNAVAILABLE = "head_unavailable";

/**
 * Préfixe de l'erreur de `hearthPlay` (et de `hearthUncleanChoice` / `hearthPlayFromPrevious`) quand héberger sans la majorité du
 * groupe demande une confirmation explicite. Formats : `confirm_host|alone|<noms hors ligne séparés par ;>` et
 * `confirm_host|best_effort|<accusés>|<membres>|<nécessaires>`. « Héberger quand même » appelle `hearthConfirmHost`, puis relance l'action.
 */
export const HEARTH_CONFIRM_HOST = "confirm_host";

export interface Services {
  authStatus(): Promise<Profile | null>;
  authBeginLogin(): Promise<DeviceCode>;
  authPollLogin(): Promise<Profile>;
  /** Abandonne la connexion Microsoft en cours côté Rust (sans effet si aucune). */
  authCancelLogin(): Promise<void>;
  authLogout(): Promise<void>;
  authOfflineLogin(name: string): Promise<Profile>;
  /** Les comptes hors ligne sont libres : toujours vrai (méthode conservée pour compatibilité). */
  offlineAvailable(): Promise<boolean>;
  /** Comptes enregistrés et compte actif. */
  authAccounts(): Promise<AccountsState>;
  /** Rend le compte actif ; renvoie son profil. */
  authSwitch(id: string): Promise<Profile>;
  /** Retire un compte. */
  authRemove(id: string): Promise<void>;
  /** Tête du skin (data URL PNG 8×8) d'un compte Microsoft, null si indisponible. */
  authSkinHead(uuid: string): Promise<string | null>;
  /** Tête du skin (data URL PNG 8×8) du joueur au pseudo donné (amis), null si inconnu ou hors réseau. */
  skinHeadByName(name: string): Promise<string | null>;

  instancesList(): Promise<Instance[]>;
  instancesCreate(input: CreateInstanceInput): Promise<Instance>;
  /** Importe un .mrpack, un zip CurseForge ou un zip brut. `target` ne sert que pour un zip sans métadonnées. */
  instancesImportMrpack(path: string, target?: ImportTarget): Promise<Instance>;
  /** Instances des autres lanceurs (Prism, CurseForge, Modrinth) : dossiers habituels, ou `path` choisi à la main. Lecture seule. */
  launcherImportScan(path?: string | null): Promise<DetectedInstance[]>;
  /** Importe l'instance du dossier `path` ; progression par `onBrowseProgress`. La source n'est jamais modifiée. */
  launcherImportRun(path: string, launcher: Launcher, opts?: LauncherImportOptions): Promise<Instance>;
  instancesLaunch(id: string): Promise<void>;
  instancesKill(id: string): Promise<void>;
  instancesDelete(id: string): Promise<void>;
  instancesUpdate(id: string, patch: InstancePatch): Promise<Instance>;
  instancesOpenFolder(id: string): Promise<void>;
  instancesLogs(id: string): Promise<string>;
  /** Data URL d'un fichier d'illustration (`icon` ou une capture de `art.screenshots`). */
  /** `maxPx` : côté maximal de la miniature (64..2048, 512 par défaut) ; grand pour un fond ou une visionneuse. */
  instancesArtImage(instanceId: string, file: string, maxPx?: number): Promise<string>;
  instancesArtSet(instanceId: string, path: string, role: "icon" | "banner"): Promise<Instance>;
  /** `auto` : recherche silencieuse de l'accueil (nom identique seulement, jamais pour une instance créée à la main). */
  instancesArtLookup(instanceId: string, auto?: boolean): Promise<Instance>;
  /** Description longue du modpack (HTML déjà nettoyé côté Rust), null sans projet d'origine. */
  instancesDescription(instanceId: string): Promise<string | null>;
  minecraftVersions(): Promise<string[]>;

  /** Teste la connexion réseau entre amis (relais, UDP, routeur). */
  netTest(): Promise<NetTest>;
  /** Octets que « Vider le cache » libérerait (mods du cache qu'aucune instance n'utilise). */
  cacheSize(): Promise<number>;
  /** Vide le cache de mods ; renvoie les octets libérés. Refusé pendant une installation, un transfert ou une partie. */
  cacheClear(): Promise<number>;
  friendMyCode(): Promise<FriendCode>;
  /** Mon lien ami `cubelink://add/<code>` (même jeton que le code : un nouveau code invalide aussi les anciens liens). */
  friendMyLink(): Promise<string>;
  /** Lien ami reçu du système (clic sur `cubelink://add/…`) pas encore repris : le rend puis l'oublie, `null` sinon. */
  friendTakePendingLink(): Promise<string | null>;
  friendRegenerateCode(): Promise<FriendCode>;
  friendList(): Promise<FriendWithPresence[]>;
  friendSendRequest(code: string): Promise<VerifyCode>;
  /** Annule la demande envoyée avec ce code : le pair est libéré tout de suite, la demande disparaît chez lui. Idempotent. */
  friendCancelRequest(code: string): Promise<void>;
  /** Reprend les adresses du code ami actuel d'un ami déjà accepté et le recontacte ; rend son nom. Recontacte l'ami (ses adresses viennent de la DHT). Refusé si ce n'est pas un ami. */
  friendRefreshFromCode(code: string): Promise<string>;
  friendRequests(q: FriendRequestsQuery): Promise<FriendRequestsPage>;
  friendAccept(publicKey: string): Promise<void>;
  friendRefuse(publicKey: string): Promise<void>;
  friendRefuseAll(): Promise<number>;
  /** Retire un ami : accès en cours révoqués, invitations et demandes de cet ami oubliées. Réussit s'il n'est déjà plus ami. */
  friendRemove(publicKey: string): Promise<void>;
  /** Règle la confiance envers un ami : `"always"` = installer ses mods inconnus sans demander (les scripts KubeJS demandent toujours l'accord). */
  friendSetTrust(publicKey: string, trust: TrustLevel): Promise<void>;
  /** Invite un ami dans mon monde ouvert (rejette en français si aucun monde n'est ouvert). */
  friendInvite(publicKey: string): Promise<void>;
  /** Invitations reçues en attente. */
  friendInvites(): Promise<Invite[]>;
  friendInviteDismiss(id: string): Promise<void>;
  /** Invité : demande à un ami de rejoindre sa partie ; attend sa décision (au plus ~2 min). */
  friendJoinRequest(publicKey: string): Promise<JoinAnswer>;
  /** Hôte : accepte (ouvre l'accès à la partie en cours) ou refuse la demande d'un ami. Rejette si elle n'est plus valable. */
  friendJoinRequestAnswer(publicKey: string, accept: boolean): Promise<void>;
  /** Hôte : demandes à rejoindre en attente de décision. */
  friendJoinRequests(): Promise<JoinRequest[]>;
  /** Invité : amis à qui j'ai demandé à rejoindre et qui n'ont pas encore répondu. */
  friendJoinAsks(): Promise<string[]>;
  /** Hôte : amis autorisés à rejoindre mon monde (invités, demandes acceptées, « tous mes amis »). */
  hostGuests(): Promise<HostGuest[]>;
  /** Hôte : retire l'accès d'un ami à mon monde. */
  hostGuestRevoke(publicKey: string): Promise<void>;
  /** Ferme le jeu en cours puis lance l'instance. */
  gameSwitch(instanceId: string): Promise<void>;
  /** Instance du jeu en cours (en préparation ou lancé), `null` sinon. */
  gameCurrent(): Promise<string | null>;
  /** Ferme le jeu en cours sans rien relancer (dans la zone intégrée : fermeture propre, le monde est enregistré). */
  gameClose(): Promise<void>;
  /** Ferme le jeu si besoin puis rejoint l'ami (plan, transfert, jeu). */
  gameJoinFriend(publicKey: string, instanceId?: string): Promise<void>;

  joinPlan(friendPublicKey: string): Promise<JoinPlan>;
  /** `manifestHash` : `JoinPlan.manifest_hash` du plan montré. `acceptUnknown` : case de confiance cochée (exigée par
   *  le backend s'il y a des mods inconnus ou non vérifiés, ou des scripts). `ramMb` : RAM de l'instance invitée
   *  (0 ou absent = « Par défaut »). */
  joinStart(friendPublicKey: string, manifestHash: string, acceptUnknown: boolean, ramMb?: number): Promise<void>;
  /** Invité, en un geste : ouvre le tunnel vers le monde de l'ami, lance l'instance invitée avec connexion automatique à 127.0.0.1:port, referme le tunnel à la fin du jeu. Suit les événements de lancement habituels. */
  /** `instanceId` vide : l'instance invitée préparée par le dernier transfert. */
  joinPlay(friendPublicKey: string, instanceId: string): Promise<void>;
  joinPause(): Promise<void>;
  joinResume(): Promise<void>;
  joinCancel(): Promise<void>;

  settingsGet(): Promise<Settings>;
  /** Mémoire physique du PC en Mo, `null` si illisible. */
  systemRamMb(): Promise<number | null>;
  settingsSet(settings: Settings): Promise<Settings>;

  /** Sauvegarde l'identité et la liste d'amis dans un fichier `.cubelink-id` chiffré par la phrase de passe (8 caractères minimum). Renvoie la clé publique. */
  identityExport(path: string, passphrase: string): Promise<string>;
  /** Vérifie une sauvegarde et la prépare ; elle remplace l'identité au redémarrage. Renvoie la clé publique à restaurer. */
  identityImport(path: string, passphrase: string): Promise<string>;
  /** Redémarre Cubelink pour appliquer la restauration préparée par `identityImport`. */
  identityRestart(): Promise<void>;

  browseSearch(q: BrowseQuery): Promise<BrowsePage>;
  browseVersions(source: BrowseSource, id: string, kind: BrowseKind, minecraft?: string, loader?: string): Promise<BrowseVersion[]>;
  browseInstall(input: BrowseInstallInput): Promise<BrowseInstallResult>;
  /** Mods seulement (autres types : résultat vide). `versionId` : juger cette version précise. */
  browseCheck(source: BrowseSource, id: string, kind: BrowseKind, instanceId: string, versionId?: string): Promise<ContentCheck>;
  modsList(instanceId: string): Promise<ModEntry[]>;
  /** Icône d'un mod lue dans son .jar (data URL 64 px), null s'il n'en a pas. */
  modsIcon(instanceId: string, file: string): Promise<string | null>;
  /** Vérifie la compatibilité des mods installés (dépendances, incompatibilités, version, loader, doublons). */
  modsCheck(instanceId: string): Promise<ModCheck>;
  modsToggle(instanceId: string, file: string, enabled: boolean): Promise<void>;
  /** Calcule les corrections possibles (sans rien modifier). */
  modsFixPlan(instanceId: string): Promise<FixPlan>;
  /** Applique les actions choisies du plan ; sauvegarde les fichiers remplacés (annulable). */
  modsFixApply(instanceId: string, planId: string, actionIds: string[]): Promise<FixResult>;
  modsFixUndo(instanceId: string, backupId: string): Promise<ModCheck>;
  /** Mise à jour disponible pour le modpack installé (Modrinth) ; null si à jour ou origine inconnue. Échoue hors ligne : l'appelant l'ignore. */
  modpackUpdateCheck(instanceId: string): Promise<ModpackUpdate | null>;
  /** Passe le modpack à `versionId` en gardant ce qui est au joueur ; l'ancien état est sauvegardé. */
  modpackUpdateApply(instanceId: string, versionId: string): Promise<ModpackUpdateResult>;
  /** Annule la mise à jour de `backupId` ; renvoie l'instance. */
  modpackUpdateUndo(instanceId: string, backupId: string): Promise<Instance>;
  /** Versions du modpack compatibles avec l'instance, de la plus récente à la plus ancienne (la version installée porte `installed`). Échoue hors ligne. */
  modpackVersions(instanceId: string): Promise<ModpackVersion[]>;
  modsRemove(instanceId: string, file: string): Promise<void>;
  modsAdd(instanceId: string, path: string): Promise<ModEntry>;
  /** Packs de ressources ou shaders de l'instance (fichiers .zip et dossiers). */
  packsList(instanceId: string, kind: PackKind): Promise<PackEntry[]>;
  /** Copie un .zip local dans l'instance (chemin absolu). */
  packsAdd(instanceId: string, kind: PackKind, path: string): Promise<PackEntry>;
  packsRemove(instanceId: string, kind: PackKind, file: string): Promise<void>;
  /** Sélecteur de fichiers natif ; renvoie les chemins choisis ([] si annulé). */
  pickFiles(opts: PickFilesOptions): Promise<string[]>;
  /** Sélecteur « Enregistrer sous » natif ; renvoie le chemin choisi (null si annulé). */
  pickSavePath(opts: PickSavePathOptions): Promise<string | null>;
  /** Sélecteur de dossier natif ; renvoie null si annulé. */
  pickFolder(): Promise<string | null>;

  onAuthState(cb: (p: Profile | null) => void): Unsubscribe;
  /** Changements de la liste des comptes ou du compte actif. */
  onAccountsState(cb: (s: AccountsState) => void): Unsubscribe;
  onLaunchState(cb: (s: LaunchState) => void): Unsubscribe;
  onLaunchLog(cb: (e: LaunchLogEvent) => void): Unsubscribe;
  onImportWarning(cb: (e: ImportWarningEvent) => void): Unsubscribe;
  onImportProgress(cb: (e: ImportProgressEvent) => void): Unsubscribe;
  onImportDeferred(cb: (e: ImportDeferredEvent) => void): Unsubscribe;
  /** État du partage hôte au montage (null si rien n'est partagé). */
  hostState(): Promise<HostState | null>;
  /** Changements d'état du partage hôte (partage prêt, monde ouvert, arrêt). */
  onHostState(cb: (e: HostState) => void): Unsubscribe;
  onTransferProgress(cb: (p: TransferProgress) => void): Unsubscribe;
  onFriendPresence(cb: (e: PresenceEvent) => void): Unsubscribe;
  /** Un lien ami vient d'être ouvert (Cubelink déjà lancé) : à reprendre avec `friendTakePendingLink`. */
  onFriendLink(cb: () => void): Unsubscribe;
  onFriendRequest(cb: (r: FriendRequest) => void): Unsubscribe;
  /** Une demande reçue a été retirée sans décision (l'ami a annulé ou le délai est écoulé) : clé publique. */
  onFriendRequestRemoved(cb: (e: { public_key: string }) => void): Unsubscribe;
  /** Ma demande d'ami envoyée a été acceptée : l'ami est créé. */
  onFriendAccepted(cb: (e: { public_key: string; name: string }) => void): Unsubscribe;
  /** Ma demande d'ami envoyée a été refusée. */
  onFriendRefused(cb: (e: { public_key: string }) => void): Unsubscribe;
  /** Ma demande d'ami envoyée est restée sans réponse (délai écoulé ou ami injoignable). Jamais émis après une annulation. */
  onFriendRequestExpired(cb: (e: { public_key: string }) => void): Unsubscribe;
  onFriendInvite(cb: (i: Invite) => void): Unsubscribe;
  /** Liste complète des invitations à chaque changement. */
  onFriendInvites(cb: (l: Invite[]) => void): Unsubscribe;
  /** Mes adresses ont changé (réseau, IPv6, port ouvert sur la box) : le code ami est à redemander. */
  onFriendCodeChanged(cb: () => void): Unsubscribe;
  /** Hôte : une demande à rejoindre vient d'arriver. */
  onFriendJoinRequest(cb: (r: JoinRequest) => void): Unsubscribe;
  /** Hôte : liste complète des demandes en attente, à chaque changement. */
  onFriendJoinRequests(cb: (l: JoinRequest[]) => void): Unsubscribe;
  /** Amis à qui j'ai demandé à rejoindre, sans réponse (friend://join_asks). */
  onFriendJoinAsks(cb: (l: string[]) => void): Unsubscribe;
  /** Liste des invités de mon monde, à chaque changement (host://guests). Aucun événement à l'échéance. */
  onHostGuests(cb: (l: HostGuest[]) => void): Unsubscribe;
  // --- serveurs de groupe (Hearth) ---
  hearthList(): Promise<HearthCard[]>;
  hearthDetail(id: string): Promise<HearthDetail>;
  /** Mondes existants d'une instance, proposés à la création. */
  hearthWorlds(instanceId: string): Promise<HearthWorld[]>;
  hearthCreate(input: HearthCreateInput): Promise<HearthCard>;
  hearthInvites(): Promise<HearthInvite[]>;
  hearthInviteAccept(groupId: string): Promise<void>;
  hearthInviteDismiss(groupId: string): Promise<void>;
  /** Le bouton unique de la carte : jouer ou rejoindre selon l'état. Rejette avec `eula_required` au premier hébergement. */
  hearthPlay(id: string): Promise<void>;
  /** Confirme « Héberger quand même » après une erreur `confirm_host|…` : valable 2 minutes pour une seule prise du serveur ; relancer ensuite l'action refusée. */
  hearthConfirmHost(id: string): Promise<void>;
  /** Repart de la dernière version complète quand `hearthPlay` a rejeté avec `head_unavailable` : crée une fourche quand l'auteur revient. */
  hearthPlayFromPrevious(id: string): Promise<void>;
  /** « Jouer depuis cette version » : démarre le serveur ici depuis une version complète de l'historique (pas la dernière) ; la partie en fait une branche, et le groupe a deux versions à départager. Rejette avec `eula_required` ou `confirm_host|…` comme `hearthPlay`. */
  hearthPlayFromVersion(id: string, versionId: string): Promise<void>;
  /** « Exporter en monde solo » : copie une version complète (`versionId`, sinon la version actuelle, ou la dernière complète sur ce PC) dans les mondes de l'instance liée, sous « <groupe> (export du groupe) », avec mon joueur remis dedans. Ne remplace jamais un monde existant. */
  hearthExportSolo(id: string, versionId?: string): Promise<HearthExport>;
  hearthStop(id: string): Promise<void>;
  hearthUncleanChoice(id: string, choice: HearthUncleanChoice): Promise<void>;
  /** Associe le modpack du groupe à une instance locale. */
  hearthSetInstance(id: string, instanceId: string): Promise<void>;
  hearthAddMember(id: string, publicKey: string): Promise<void>;
  hearthRemoveMember(id: string, publicKey: string): Promise<void>;
  /** Rejette avec une `HearthLeaveError` (`last_member`, `unreachable`, `other`) : rien n'est supprimé, c'est à l'écran de proposer la suite. */
  /** `force` : ne pas attendre l'envoi de ma dernière partie (elle est perdue pour le groupe si elle n'est pas partie). */
  hearthLeave(id: string, force?: boolean): Promise<void>;
  /** Supprime le serveur de CE PC seulement, sans prévenir le groupe (choix explicite après « personne n'est joignable » ou « dernier membre », jamais un repli automatique). */
  hearthForget(id: string): Promise<void>;
  hearthVote(id: string, proposalId: string): Promise<void>;
  hearthContinueWithout(id: string, publicKey: string): Promise<void>;
  hearthPackUpdate(id: string, instanceId: string): Promise<void>;
  /** Lie au groupe une de mes instances qui a déjà son modpack (même empreinte), sans transfert ; rend son nom, ou `null`. */
  hearthPackLinkLocal(id: string): Promise<string | null>;
  /** Cherche un membre en ligne qui a le modpack du groupe et rend son plan de réception (rejette si personne n'est joignable). */
  hearthPackPlan(id: string): Promise<HearthPackPlan>;
  /** Démarre le transfert du modpack depuis `from` ; progression par les mêmes événements transfer://progress que `joinStart`. À la fin, l'instance est créée et liée au groupe (hearth://state). */
  hearthPackInstall(id: string, from: string, manifestHash: string, acceptUnknown: boolean): Promise<void>;
  hearthRestore(id: string, versionId: string): Promise<void>;
  hearthResolveFork(id: string, versionId: string): Promise<void>;
  /** Publie une fin de partie non publiée, mise de côté après un plantage : une nouvelle version, enfant de celle dont elle est partie. */
  hearthOrphanPublish(id: string, orphanId: string): Promise<void>;
  /** Supprime une fin de partie non publiée mise de côté. */
  hearthOrphanDiscard(id: string, orphanId: string): Promise<void>;
  hearthSetBackground(id: string, on: boolean): Promise<void>;
  hearthEula(): Promise<HearthEula>;
  hearthEulaAccept(): Promise<void>;
  /** Interrupteur de sécurité « Serveurs de groupe (expérimental) » : désactivé par défaut. Coupé, les commandes `hearth*` refusent. */
  hearthEnabled(): Promise<boolean>;
  hearthSetEnabled(enabled: boolean): Promise<void>;
  /** Liste complète des cartes à chaque changement. */
  onHearthState(cb: (l: HearthCard[]) => void): Unsubscribe;
  /** Liste complète des invitations de groupe en attente. */
  onHearthInvites(cb: (l: HearthInvite[]) => void): Unsubscribe;
  onHearthHandover(cb: (e: HearthHandover) => void): Unsubscribe;
  onHearthHostPrompt(cb: (e: HearthHostPrompt) => void): Unsubscribe;
  onHearthRamWarning(cb: (e: HearthRamWarning) => void): Unsubscribe;
  onUnknownMods(cb: (e: UnknownModsEvent) => void): Unsubscribe;
  onTransferErrorDetails(cb: (e: TransferErrorDetails) => void): Unsubscribe;
  onBrowseProgress(cb: (e: BrowseProgressEvent) => void): Unsubscribe;
  onModsFixProgress(cb: (e: FixProgressEvent) => void): Unsubscribe;
  /** Fichiers déposés sur la fenêtre (glisser-déposer natif). */
  onFilesDropped(cb: (paths: string[]) => void): Unsubscribe;
  updateState(): Promise<UpdateState>;
  /** Vérification manuelle ; une version trouvée est seulement proposée (phase `available`), jamais téléchargée. */
  updateCheck(): Promise<UpdateState>;
  /** Télécharge la version proposée, sur demande explicite de l'utilisateur. */
  updateDownload(): Promise<UpdateState>;
  /** Redémarre et installe la mise à jour téléchargée (rejette si une partie est en cours). */
  updateInstall(): Promise<void>;
  onUpdateState(cb: (s: UpdateState) => void): Unsubscribe;
  /** Invité : liaison du tunnel vers l'hôte (tunnel://state). Émis seulement pendant un tunnel ouvert. */
  onTunnelState(cb: (e: TunnelStateEvent) => void): Unsubscribe;

  /** Zone de jeu intégrée (Windows, Linux X11) : elle existe sur ce système. */
  stageSupported(): Promise<boolean>;
  /** Redonne sa chance à la Scène après une coupure de session ; vrai si le prochain lancement ira dans la zone de jeu. */
  stageRetry(): Promise<boolean>;
  stageState(): Promise<StageState>;
  /** Bascule entre le jeu (`true`) et le launcher (bouton de la barre de titre). */
  stageView(game: boolean): Promise<void>;
  /** Ouvre ou ferme le panneau « en jeu » (Échap, bouton Fermer). */
  stagePanel(open: boolean): Promise<void>;
  /** Publie à Rust le rectangle de la zone de jeu mesuré dans le DOM. */
  stageLayout(layout: StageLayout): Promise<void>;
  /** Met la fenêtre du launcher en plein écran ou l'en sort (plein écran du jeu intégré). */
  setFullscreen(on: boolean): Promise<void>;
  onStageState(cb: (s: StageState) => void): Unsubscribe;
  /** Charge utile brute : `useStageFallback` la valide. */
  onStageFallback(cb: (f: StageFallback) => void): Unsubscribe;
  /** Le jeu demande (F11) ou quitte le plein écran. */
  onStageFullscreen(cb: (on: boolean) => void): Unsubscribe;
}
