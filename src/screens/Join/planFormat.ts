// Plan de rejoindre : état du plan, indice de mémoire et formats de tailles.
import type { JoinPlan, ManifestFile } from "../../services/types";

/** Conseil RAM selon la taille du pack (nombre de mods reçus) ; mêmes seuils que la mémoire « Automatique » (`auto_ram_mb`). */
export function ramHint(files: ManifestFile[]): string | undefined {
  const mods = files.filter((f) => f.path.startsWith("mods/") && f.path.endsWith(".jar")).length;
  if (mods >= 250) return `Ce modpack compte ${mods} mods : prévois 8 Go ou plus.`;
  if (mods >= 100) return `Ce modpack compte ${mods} mods : 6 Go ou plus conseillés.`;
  return undefined;
}

export type PlanState =
  | { kind: "loading" }
  | { kind: "ready"; plan: JoinPlan }
  | { kind: "error"; message: string };

export const mo = (bytes: number) => `${(bytes / 1_000_000).toLocaleString("fr-FR", { maximumFractionDigits: 1 })} Mo`;
/** Taille lisible pour l'espace disque : en Go dès 1 Go, sinon en Mo. */
const go = (bytes: number, round: (n: number) => number) =>
  `${(round(bytes / 100_000_000) / 10).toLocaleString("fr-FR", { maximumFractionDigits: 1 })} Go`;
/** `need` arrondi au-dessus et `free` au-dessous : jamais « il te faut 2 Go, il en reste 2 Go » alors que l'un manque. */
export const taille = (bytes: number, round: (n: number) => number = Math.round) =>
  bytes >= 1_000_000_000 ? go(bytes, round) : mo(bytes);
export const stagger = (i: number) => ({ "--i": i }) as React.CSSProperties;
