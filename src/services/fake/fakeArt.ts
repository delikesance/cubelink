// Vignettes et images simulées des modpacks.
import type { InstanceArt } from "../types";

export const KNOWN_ART: Array<{ match: string; id: string; title: string; author: string; color: string; source: "curseforge" | "modrinth" }> = [
  { match: "all the mods 10", id: "atm10", title: "All the Mods 10", author: "ATM Team", color: "#2f6fed", source: "curseforge" },
  { match: "prominence", id: "prominence", title: "Prominence II", author: "Moosniffer", color: "#c0392b", source: "modrinth" },
  { match: "better minecraft", id: "bmc", title: "Better Minecraft", author: "Lunapixel", color: "#27ae60", source: "modrinth" },
];

export function makeArt(id: string, title: string, author: string, color: string, source: "curseforge" | "modrinth" | "custom"): InstanceArt {
  return {
    source, project_id: id, title, author, summary: `${title} : un modpack de démonstration.`, color,
    icon: "icon.png", screenshots: [1, 2, 3, 4].map((n) => `screenshot-${n}.png`),
    page_url: source === "custom" ? null : `https://example.test/${source}/${id}`,
  };
}

function shade(hex: string, k: number): string {
  const n = parseInt(hex.slice(1), 16);
  const c = (v: number) => Math.max(0, Math.min(255, Math.round(v * k))).toString(16).padStart(2, "0");
  return `#${c(n >> 16)}${c((n >> 8) & 255)}${c(n & 255)}`;
}

/** SVG dégradé encodé en data URL, distinct par (couleur, texte). */
export function svgImage(color: string, label: string, file: string): string {
  const esc = label.replace(/[<>&"]/g, "");
  const big = file.startsWith("icon");
  const [w, h] = big ? [128, 128] : [320, 180];
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}">`
    + `<defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="${color}"/>`
    + `<stop offset="1" stop-color="${shade(color, 0.45)}"/></linearGradient></defs>`
    + `<rect width="${w}" height="${h}" fill="url(#g)"/>`
    + `<text x="${w / 2}" y="${h / 2}" fill="#fff" font-family="sans-serif" font-size="${big ? 18 : 20}" text-anchor="middle">${esc}</text>`
    + `<text x="${w / 2}" y="${h - 10}" fill="#ffffffaa" font-family="sans-serif" font-size="11" text-anchor="middle">${file}</text></svg>`;
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}

