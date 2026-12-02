// Règles et libellés de la création d'instance : nom valide, loaders, instances détectées.
import type { DetectedInstance, Launcher, Loader } from "../../services/types";

export const RECOMMENDED_VERSION = "1.21.1";
const FORBIDDEN = /[<>:"/\\|?*]/;
export const LOADERS: { value: Loader; label: string }[] = [
  { value: "vanilla", label: "Aucun" },
  { value: "neoforge", label: "NeoForge" },
  { value: "fabric", label: "Fabric" },
  { value: "quilt", label: "Quilt" },
  { value: "forge", label: "Forge" },
];
export const isPack = (p: string) => /\.(mrpack|zip)$/i.test(p);
export const LAUNCHER_LABEL: Record<Launcher, string> = { prism: "Prism", curseforge: "CurseForge", modrinth: "Modrinth" };
const LOADER_LABEL: Record<Loader, string> = { vanilla: "Sans mods", neoforge: "NeoForge", fabric: "Fabric", quilt: "Quilt", forge: "Forge" };

/** « Minecraft 1.21.1 · Fabric 0.16.5 · 42 mods · mondes » : ce que le joueur reconnaît de son instance. */
export function describeDetected(d: DetectedInstance): string {
  const loader = d.loader.loader === "vanilla" ? LOADER_LABEL.vanilla : `${LOADER_LABEL[d.loader.loader]}${d.loader.version ? ` ${d.loader.version}` : ""}`;
  const parts = [`Minecraft ${d.minecraft}`, loader];
  if (d.mod_count > 0) parts.push(`${d.mod_count} mod${d.mod_count > 1 ? "s" : ""}`);
  if (d.has_saves) parts.push("avec ses mondes");
  return parts.join(" · ");
}

/** Renvoie un message d'erreur en français, ou null si le nom est valide. */
export function validateName(raw: string): string | null {
  const name = raw.trim();
  if (!name) return "Le nom de l'instance est obligatoire.";
  if (name.length > 64) return "Le nom ne peut pas dépasser 64 caractères.";
  if (FORBIDDEN.test(name)) return "Le nom ne peut pas contenir les caractères < > : \" / \\ | ? *";
  return null;
}

export function messageOf(e: unknown): string {
  if (e instanceof Error && e.message) return e.message;
  if (typeof e === "string" && e) return e;
  return "L'opération a échoué. Réessaie dans un instant.";
}
