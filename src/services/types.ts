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
  AccountInfo, BrowseKind, BrowseSource, BrowseVersion, FriendRequest,
  Launcher, Loader, ModEntry, PackEntry, Presence, Profile, StageState,
} from "./bindings";
import type { LoaderSpec, Presence } from "./bindings";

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
export type FriendWithPresence = B.FriendWithPresence_Serialize;
export type HostState = B.HostState_Serialize;
export type Instance = B.Instance_Serialize;
/** Illustration d'une instance. `source` : "curseforge", "modrinth" ou "custom". */
export type InstanceArt = B.InstanceArt_Serialize;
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
export type LaunchState = B.LaunchStateEvent_Serialize;

/** Liaison du tunnel invité : `closed` = le tunnel vient d'être fermé (fin de partie, remplacement) ; `lost` est terminal. */
type TunnelLink = "ok" | "reconnecting" | "lost" | "closed";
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

export type HearthMemberLite = B.HearthMemberLite;
/** Plan de réception du modpack d'un groupe : le membre en ligne qui le fournit et ce qui sera reçu. */
export type HearthPackPlan = B.HearthPackPlan_Serialize;
export type HearthCard = B.HearthCard_Serialize;
export type HearthInvite = B.HearthInvite;
export type HearthWorld = B.HearthWorld;
// Champs `String` côté Rust, à valeurs fixes : le front les resserre (voir `core/src/types.rs`).
export type HearthMember = Omit<B.HearthMember_Serialize, "sync"> & { sync: "ok" | "behind" | "unknown" };
type HearthVersion = Omit<B.HearthVersion, "kind"> & { kind: "session" | "checkpoint" | "restore" };
export type HearthProposal = Omit<B.HearthProposal_Serialize, "kind"> & {
  kind: "continue_without" | "add_member" | "remove_member" | "pack_update" | "set_governance" | "leave";
};
export type HearthExport = B.HearthExport;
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
export type { Services } from "./services";
