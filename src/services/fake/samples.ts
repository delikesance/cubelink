// Données de départ du faux service : amis, demandes, manifeste, instances détectées.
import type { DetectedInstance, FriendRequest, Manifest } from "../types";

const NAMES = ["Alex", "Steve", "Noor", "Mika", "Zoe", "Liam", "Inès", "Hugo", "Lola", "Ravi"];
export const NOW = 1_760_000_000;

export function hex(seed: number, len: number): string {
  let s = seed >>> 0 || 1;
  let out = "";
  while (out.length < len) {
    s = (Math.imul(s, 1664525) + 1013904223) >>> 0;
    out += s.toString(16).padStart(8, "0");
  }
  return out.slice(0, len);
}

export function verifyCode(seed: number): string {
  const h = hex(seed, 16).toUpperCase();
  return [0, 4, 8, 12].map((i) => h.slice(i, i + 4)).join(" · ");
}

export function makeRequest(i: number): FriendRequest {
  return {
    public_key: hex(1000 + i, 64),
    name: `${NAMES[i % NAMES.length]}${i}`,
    verify_code: verifyCode(i + 1),
    received_at: NOW - i * 60,
  };
}

export function makeManifest(): Manifest {
  const files = Array.from({ length: 94 }, (_, i) => ({
    path: `mods/mod-${String(i + 1).padStart(2, "0")}.jar`,
    size: 1_000_000 + i * 10_000,
    sha256: hex(i + 1, 64),
  }));
  return {
    name: "Create: Aeronautics",
    minecraft: "1.21.1",
    loader: { loader: "neoforge", version: "21.1.77" },
    java_major: 21,
    files,
  };
}

/** Instances « trouvées » par défaut chez les autres lanceurs. */
export const DEFAULT_DETECTED: DetectedInstance[] = [
  { launcher: "prism", name: "Aventure entre amis", path: "C:\\Users\\Alex\\AppData\\Roaming\\PrismLauncher\\instances\\Aventure", minecraft: "1.21.1",
    loader: { loader: "fabric", version: "0.16.5" }, mod_count: 42, has_saves: true, unsupported: null },
  { launcher: "curseforge", name: "All the Mods 10", path: "C:\\Users\\Alex\\curseforge\\minecraft\\Instances\\ATM10", minecraft: "1.21.1",
    loader: { loader: "neoforge", version: "21.1.77" }, mod_count: 380, has_saves: false, unsupported: null },
  { launcher: "modrinth", name: "Survie vanilla", path: "C:\\Users\\Alex\\AppData\\Roaming\\ModrinthApp\\profiles\\Survie", minecraft: "1.20.4",
    loader: { loader: "vanilla", version: "" }, mod_count: 0, has_saves: true, unsupported: null },
  { launcher: "prism", name: "Vieux pack", path: "C:\\Users\\Alex\\AppData\\Roaming\\PrismLauncher\\instances\\Vieux", minecraft: "1.8.9",
    loader: { loader: "vanilla", version: "" }, mod_count: 12, has_saves: false, unsupported: "le loader « liteloader » n'est pas géré par Cubelink" },
];
