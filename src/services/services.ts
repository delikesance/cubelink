// Contrat des services du front : une méthode par commande ou événement (vrai service Tauri, faux service en mémoire).
import type { BrowseKind, BrowseSource, BrowseVersion, FriendCode, FriendRequest, Launcher, ModEntry, PackEntry, Profile, StageState, TrustLevel, VerifyCode } from "./bindings";

import type { PackKind, AccountsState, DetectedInstance, BrowseInstallResult, BrowsePage, ContentCheck, FixPlan, FixResult, FriendWithPresence, HostState, Instance, ModpackUpdate, ModpackVersion, ModpackUpdateResult, Invite, JoinPlan, ModCheck, NetTest, Settings, TransferProgress, UpdateState, BrowseQuery, BrowseInstallInput, InstancePatch, JoinRequest, HostGuest, JoinAnswer, DeviceCode, ImportTarget, CreateInstanceInput, FriendRequestsQuery, FriendRequestsPage, LaunchState, TunnelStateEvent, PresenceEvent, UnknownModsEvent, TransferErrorDetails, LaunchLogEvent, ImportWarningEvent, ImportProgressEvent, ImportDeferredEvent, FixProgressEvent, BrowseProgressEvent, StageFallback, StageLayout, LauncherImportOptions, PickFilesOptions, PickSavePathOptions, Unsubscribe, HearthPackPlan, HearthCard, HearthInvite, HearthWorld, HearthExport, HearthDetail, HearthEula, HearthHandover, HearthHostPrompt, HearthRamWarning, HearthCreateInput, HearthUncleanChoice } from "./types";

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

