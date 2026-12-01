#!/usr/bin/env node
// Plafond de taille des fichiers de code (AGENTS.md, « Code ») : 400 lignes au plus.
// Les fichiers hérités plus longs sont listés dans scripts/size-budget.json avec leur taille du jour :
// ils peuvent rétrécir, jamais grossir, et aucun nouveau fichier ne peut y entrer.
// Usage : node scripts/check-size.mjs            vérifie (code 1 si un fichier dépasse)
//         node scripts/check-size.mjs --update   resserre le budget sur les tailles actuelles
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

export const LIMIT = 400;
const BUDGET_FILE = 'scripts/size-budget.json';
const CODE = /\.(rs|ts|tsx|mjs|js|css|sh|py|ps1)$/;
const GENERATED = new Set(['src/services/bindings.ts']);

export const isCode = (path) => CODE.test(path) && !GENERATED.has(path);

export const lineCount = (text) => (text === '' ? 0 : text.split('\n').length - (text.endsWith('\n') ? 1 : 0));

/** Erreurs : fichiers au-dessus du plafond hors budget, ou au-dessus de leur budget. Stale : budget à resserrer. */
export function check(sizes, budget) {
  const errors = [];
  for (const [path, lines] of sizes) {
    if (lines <= LIMIT) continue;
    const max = budget[path];
    if (max === undefined) errors.push(`${path} : ${lines} lignes, plafond ${LIMIT}. Découper le fichier.`);
    else if (lines > max) errors.push(`${path} : ${lines} lignes, budget ${max}. Un fichier hérité ne grossit plus : découper.`);
  }
  const stale = Object.keys(budget).filter((path) => !((sizes.get(path) ?? 0) >= budget[path]));
  return { errors, stale };
}

/** Nouveau budget : chaque entrée baisse à la taille actuelle ; une entrée revenue sous le plafond disparaît. */
export function tighten(sizes, budget) {
  const entries = Object.entries(budget)
    .map(([path, max]) => [path, Math.min(max, sizes.get(path) ?? 0)])
    .filter(([, max]) => max > LIMIT)
    .sort(([a], [b]) => a.localeCompare(b));
  return Object.fromEntries(entries);
}

function currentSizes() {
  const listed = execFileSync('git', ['ls-files', '-z', '--cached', '--others', '--exclude-standard'], { encoding: 'utf8' });
  const files = [...new Set(listed.split('\0'))].filter((p) => isCode(p) && existsSync(p));
  return new Map(files.map((p) => [p, lineCount(readFileSync(p, 'utf8'))]));
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  const budget = JSON.parse(readFileSync(BUDGET_FILE, 'utf8'));
  const sizes = currentSizes();
  if (process.argv.includes('--update')) {
    const next = tighten(sizes, budget);
    writeFileSync(BUDGET_FILE, JSON.stringify(next, null, 2) + '\n');
    console.log(`Budget resserré : ${Object.keys(next).length} fichier(s) au-dessus de ${LIMIT} lignes.`);
  } else {
    const { errors, stale } = check(sizes, budget);
    for (const e of errors) console.error(e);
    if (stale.length) console.log(`Budget à resserrer (${stale.length} fichier(s) ont rétréci) : npm run size:update`);
    if (errors.length) process.exit(1);
    console.log(`Tailles OK : ${Object.keys(budget).length} fichier(s) hérités au-dessus de ${LIMIT} lignes.`);
  }
}
