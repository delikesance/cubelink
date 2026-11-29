// Répartition des fichiers E2E entre les morceaux de la CI (job e2e-windows, matrice `shard`).
// `playwright --shard` découpe la liste dans l'ordre des fichiers : les longs scénarios de transfert (01 à 06) tombaient
// tous dans le premier morceau (5 min 20 contre ~2 min pour les autres). Ici, chaque fichier va au morceau le moins
// chargé, du plus long au plus court, d'après les durées mesurées. Un fichier absent de DURATIONS compte DEFAULT_SECONDS.
//   node e2e/harness/shards.mjs <morceau 1..n> <n>   → noms des fichiers du morceau, séparés par des espaces
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const E2E = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

/** Secondes cumulées par fichier (somme des tests, run CI 46265188074). À rafraîchir quand un fichier change beaucoup. */
export const DURATIONS = {
  '01-add-friend': 116,
  '02-join': 12,
  '03-install': 215,
  '04-launch': 48,
  '05-unknown-mod': 15,
  '05b-curseforge-mod': 10,
  '06-failures': 265,
  '07-reseau': 16,
  '08-a11y': 160,
  '09-sizes': 64,
  '10-browse': 20,
  '11-art': 16,
  '13-join-play': 16,
  '17-accounts': 108,
  '18-invites-overlay': 104,
  '19-hearth': 16,
  '20-cache': 6,
  '20-modpack-update': 7,
  '21-modpack-update-cf': 7
};
export const DEFAULT_SECONDS = 30;
// Scénarios réels (vrai jeu, vrai compte) : ignorés en CI sans leurs variables E2E_REAL*, ils ne coûtent rien.
for (const real of ['12-multiplayer-real', '14-real-minecraft', '15-real-guest', '16-real-guest-account']) DURATIONS[real] = 0;
DURATIONS.smoke = 4;

/** Fichiers `*.spec.ts` de `e2e/` (sous-dossiers compris, sans artefacts), noms de base triés. */
export function listSpecs(root = E2E) {
  const out = [];
  const walk = (dir) => {
    for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
      if (e.isDirectory() && !['artifacts', 'node_modules'].includes(e.name)) walk(path.join(dir, e.name));
      else if (e.isFile() && e.name.endsWith('.spec.ts')) out.push(e.name);
    }
  };
  walk(root);
  return out.sort();
}

const secondsOf = (spec, durations) => durations[spec.replace(/\.spec\.ts$/, '')] ?? DEFAULT_SECONDS;

/** Répartit `specs` en `total` morceaux (le plus long d'abord, vers le moins chargé). Déterministe. */
export function assignShards(specs, total, durations = DURATIONS) {
  if (!Number.isInteger(total) || total < 1) throw new Error(`nombre de morceaux invalide : ${total}`);
  const shards = Array.from({ length: total }, () => ({ load: 0, files: [] }));
  const ordered = [...specs].sort((a, b) => secondsOf(b, durations) - secondsOf(a, durations) || a.localeCompare(b));
  for (const spec of ordered) {
    const target = shards.reduce((best, s) => (s.load < best.load ? s : best), shards[0]);
    target.files.push(spec);
    target.load += secondsOf(spec, durations);
  }
  return shards.map((s) => ({ load: s.load, files: s.files.sort() }));
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [index, total] = process.argv.slice(2).map(Number);
  const shards = assignShards(listSpecs(), total);
  const mine = shards[index - 1];
  // Un morceau vide ferait tourner TOUTE la suite (playwright sans filtre) : on refuse.
  if (!mine || mine.files.length === 0) {
    console.error(`morceau ${index}/${total} vide ou inexistant`);
    process.exit(1);
  }
  console.error(`morceau ${index}/${total} : ~${mine.load} s, ${mine.files.length} fichier(s)`);
  console.log(mine.files.join(' '));
}
