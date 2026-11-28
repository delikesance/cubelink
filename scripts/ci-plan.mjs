// Quels jobs de la CI réveille un ensemble de fichiers modifiés (un chemin par ligne sur l'entrée standard).
// Sortie : lignes `clé=valeur` pour $GITHUB_OUTPUT (rust, front, e2e, agent, deps).
// Règle de prudence : un fichier qu'aucune règle ne reconnaît (workflow, script, empaquetage...) réveille tout ;
// une liste vide aussi (changements inconnus). Tests : node --test scripts/ci-plan.test.mjs
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

export const ALL = Object.freeze({ rust: true, front: true, e2e: true, agent: true, deps: true });

/** Fichiers sans effet sur le code vérifié. docs/contrats.md n'en fait pas partie : le test des liaisons Rust le lit. */
const IGNORED = [/^docs\/(?!contrats\.md$)/, /^(?!docs\/contrats\.md$).*\.md$/i, /^LICENSE$/, /^\.claude\//, /^\.agents\//];

/** Chaque règle : un motif et les jobs qu'il réveille. Un fichier peut en toucher plusieurs. */
const RULES = [
  { re: /^docs\/contrats\.md$/, jobs: ['rust'] },
  { re: /^src\/services\/bindings\.ts$/, jobs: ['front', 'rust'] },
  { re: /^(src|public)\//, jobs: ['front'] },
  { re: /^(package(-lock)?\.json|index\.html|(vite|vitest|eslint)\.config\.[cm]?[jt]s|tsconfig[^/]*\.json)$/, jobs: ['front'] },
  { re: /^core\/resources\/lan-agent\//, jobs: ['agent', 'rust'] },
  { re: /(^|\/)Cargo\.(toml|lock)$|^deny\.toml$/, jobs: ['rust', 'deps'] },
  { re: /^(core|p2p|host|src-tauri)\/|^rust-toolchain\.toml$|^\.cargo\//, jobs: ['rust'] },
  { re: /^e2e\//, jobs: ['e2e'] },
];

/** Jobs à lancer pour ces fichiers. Les E2E suivent tout changement du front ou du Rust. */
export function classify(files) {
  if (files.length === 0) return { ...ALL };
  const out = { rust: false, front: false, e2e: false, agent: false, deps: false };
  for (const f of files) {
    const hits = RULES.filter((r) => r.re.test(f));
    if (hits.length === 0) {
      if (IGNORED.some((re) => re.test(f))) continue;
      return { ...ALL };
    }
    for (const r of hits) for (const j of r.jobs) out[j] = true;
  }
  out.e2e = out.e2e || out.rust || out.front;
  return out;
}

export function toOutputs(plan) {
  return ['rust', 'front', 'e2e', 'agent', 'deps'].map((k) => `${k}=${plan[k]}`).join('\n') + '\n';
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  const files = readFileSync(0, 'utf8').split('\n').map((l) => l.trim()).filter(Boolean);
  process.stdout.write(toOutputs(classify(files)));
}
