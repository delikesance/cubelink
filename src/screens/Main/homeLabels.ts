// Libellés de l'accueil : loader, méta d'un modpack, nombre d'amis, onglets de la colonne d'amis.
import type { Instance } from "../../services";
import { badgeText } from "./sessions";

const LOADERS: Record<string, string> = {
  vanilla: "Vanilla", neoforge: "NeoForge", fabric: "Fabric", quilt: "Quilt", forge: "Forge",
};
const loaderLabel = (i: Instance) => LOADERS[i.loader.loader] ?? i.loader.loader;

export const shortMeta = (i: Instance) => `${i.minecraft} · ${loaderLabel(i)}`;
export const friendsHere = (n: number) => (n === 1 ? "1 ami y joue" : `${badgeText(n)} amis y jouent`);
export const TABS = ["En partie", "En ligne", "Tous"] as const;
