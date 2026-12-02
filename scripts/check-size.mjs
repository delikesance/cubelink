#!/usr/bin/env node
// Plafond de taille des fichiers de code (AGENTS.md, « Code ») : 400 lignes au plus, fichiers générés exceptés.
// Usage : node scripts/check-size.mjs   (code 1 et liste des fichiers en trop si l'un dépasse)
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

export const LIMIT = 400;
const CODE = /\.(rs|ts|tsx|mjs|js|css|sh|py|ps1)$/;
const GENERATED = new Set(['src/services/bindings.ts']);

export const isCode = (path) => CODE.test(path) && !GENERATED.has(path);

export const lineCount = (text) => (text === '' ? 0 : text.split('\n').length - (text.endsWith('\n') ? 1 : 0));

/** Messages d'erreur des fichiers au-dessus du plafond. */
export const oversized = (sizes) =>
  [...sizes].filter(([, lines]) => lines > LIMIT).map(([path, lines]) => `${path} : ${lines} lignes, plafond ${LIMIT}. Découper le fichier.`);

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  const listed = execFileSync('git', ['ls-files', '-z', '--cached', '--others', '--exclude-standard'], { encoding: 'utf8' });
  const files = [...new Set(listed.split('\0'))].filter((p) => isCode(p) && existsSync(p));
  const errors = oversized(new Map(files.map((p) => [p, lineCount(readFileSync(p, 'utf8'))])));
  for (const e of errors) console.error(e);
  if (errors.length) process.exit(1);
  console.log(`Tailles OK : ${files.length} fichiers de code, aucun au-dessus de ${LIMIT} lignes.`);
}
