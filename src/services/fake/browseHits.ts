// Résultats de recherche et versions simulés du navigateur de mods.
import type { BrowseHit, BrowseKind, BrowseSource, BrowseVersion } from "../types";

const KIND_WORDS: Record<BrowseKind, string[]> = {
  modpack: ["Aventure", "Technologie", "Magie", "Skyblock", "Survie", "Exploration", "Industrie", "Médiéval"],
  mod: ["Sodium", "Iris", "Lithium", "Create", "Jade", "Xaero", "Farmers", "Biomes", "Backpacks", "Waystones"],
  resourcepack: ["Faithful", "Bare Bones", "Vanilla Tweaks", "Soartex", "Mizuno", "Stay True", "Default Dark", "Pixel"],
  shader: ["Complementary", "BSL", "Sildur", "Photon", "Rethinking Voxels", "Solas", "Nostalgia", "Chocapic"],
};
const AUTHORS = ["Mojave", "Kaelis", "Ninox", "Tarn", "Brindille", "Orfeo"];
const SUFFIXES = ["Reborn", "Plus", "Lite", "Remix", "Ultimate"];
const KIND_LABEL: Record<BrowseKind, string> = {
  modpack: "un modpack", mod: "un mod", shader: "un shader", resourcepack: "un pack de ressources",
};

export function slug(s: string): string {
  return s.toLowerCase().normalize("NFD").replace(/[̀-ͯ]/g, "").replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
}

function makeHits(): BrowseHit[] {
  const hits: BrowseHit[] = [];
  for (const source of ["curseforge", "modrinth"] as BrowseSource[]) {
    for (const kind of Object.keys(KIND_WORDS) as BrowseKind[]) {
      const words = KIND_WORDS[kind];
      for (let i = 0; i < 36; i++) {
        const base = words[i % words.length];
        const name = i < words.length ? base : `${base} ${SUFFIXES[Math.floor(i / words.length) % 5]} ${i}`;
        hits.push({
          source, kind, id: `${source}-${kind}-${i}`, name,
          summary: `${name} : ${KIND_LABEL[kind]} pour Minecraft.`,
          author: AUTHORS[i % AUTHORS.length],
          icon_url: i % 4 === 3 ? null : `https://cdn.example.test/${source}/${slug(name)}.png`,
          downloads: Math.max(100, 5_000_000 - i * 131_071 + (source === "modrinth" ? 12_345 : 0)),
          page_url: source === "modrinth"
            ? `https://modrinth.com/${kind}/${slug(name)}`
            : `https://www.curseforge.com/minecraft/${kind}s/${slug(name)}`,
          downloadable: !(source === "curseforge" && i % 6 === 5),
        });
      }
    }
  }
  return hits;
}
export const HITS = makeHits();

export function makeVersions(hit: BrowseHit): BrowseVersion[] {
  const defs: Array<[string, string[], string[]]> = [
    ["1.2.0", ["1.21.4", "1.21.1"], ["neoforge", "fabric"]],
    ["1.1.3", ["1.21.1"], ["neoforge"]],
    ["1.0.5", ["1.20.1"], ["forge", "fabric"]],
  ];
  const withLoader = hit.kind === "mod" || hit.kind === "modpack";
  return defs.map(([v, mc, loaders], i) => ({
    id: `${hit.id}-v${v}`, name: `${hit.name} ${v}`, minecraft: mc, loaders: withLoader ? loaders : [],
    published: new Date(Date.UTC(2025, 10 - i * 3, 12)).toISOString(), downloadable: hit.downloadable,
  }));
}

