// Libellés de la page d'instance : loader, mods, ligne de méta, durée, onglets.
import type { Instance } from "../../services";

const LOADERS: Record<string, string> = { vanilla: "Vanilla", neoforge: "NeoForge", fabric: "Fabric", quilt: "Quilt", forge: "Forge" };
const loaderLabel = (i: Instance) => LOADERS[i.loader.loader] ?? i.loader.loader;
const modsLabel = (n: number) => `${n} mod${n > 1 ? "s" : ""}`;
/** « Minecraft 1.21.1 · NeoForge 21.1.250 · 329 mods ». */
export const metaLine = (i: Instance) =>
  [`Minecraft ${i.minecraft}`, `${loaderLabel(i)}${i.loader.loader !== "vanilla" && i.loader.version ? ` ${i.loader.version}` : ""}`, modsLabel(i.mod_count)].join(" · ");

export const clock = (ms: number) => {
  const s = Math.max(0, Math.floor(ms / 1000));
  const p = (n: number) => String(n).padStart(2, "0");
  return `${p(Math.floor(s / 3600))}:${p(Math.floor((s % 3600) / 60))}:${p(s % 60)}`;
};

export const TABS = [
  { id: "apercu", label: "Aperçu" },
  { id: "mods", label: "Mods" },
  { id: "packs", label: "Packs & shaders" },
  { id: "reglages", label: "Réglages" },
  { id: "logs", label: "Logs" },
] as const;
export type TabId = (typeof TABS)[number]["id"];

/**
 * Bannière d'ambiance en haut de la page : première capture du pack (sinon son icône), floutée et estompée vers le fond.
 * Sans image : rien (le fond reste uni).
 */
