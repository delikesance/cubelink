// Quelles crates du workspace vérifier pour un ensemble de fichiers modifiés (un chemin par ligne sur l'entrée standard) :
// les crates touchées et toutes celles qui en dépendent. Sortie : un nom de crate par ligne, triés.
// Utilisé par scripts/verify.sh. Tests : node --test scripts/rust-scope.test.mjs
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

/** Fichiers qui changent la compilation de tout le workspace. */
const WHOLE_WORKSPACE = [/^Cargo\.(toml|lock)$/, /^rust-toolchain(\.toml)?$/, /^\.cargo\//, /^\.config\//];
/** Fichiers hors crate lus par les tests de `cubelink` (test des liaisons Specta, faux serveurs des scénarios). */
const READ_BY_APP_TESTS = [/^docs\/contrats\.md$/, /^src\/services\/bindings\.ts$/, /^tests-fixtures\//];
const APP_CRATE = 'cubelink';

/** Crate propriétaire d'un fichier : celle dont le dossier est le plus long préfixe du chemin. */
function ownerOf(file, packages) {
  const owners = packages.filter((p) => file.startsWith(p.dir + '/'));
  return owners.sort((a, b) => b.dir.length - a.dir.length)[0]?.name;
}

/** Ajoute à `picked` toutes les crates qui dépendent (transitivement) d'une crate déjà choisie. */
function withDependents(picked, packages) {
  const out = new Set(picked);
  let grew = true;
  while (grew) {
    grew = false;
    for (const p of packages) {
      if (!out.has(p.name) && p.deps.some((d) => out.has(d))) {
        out.add(p.name);
        grew = true;
      }
    }
  }
  return out;
}

/**
 * @param {string[]} files chemins relatifs à la racine du dépôt
 * @param {{name: string, dir: string, deps: string[]}[]} packages crates du workspace (dir relatif, deps internes)
 * @returns {string[]} crates à vérifier, triées
 */
export function rustScope(files, packages) {
  if (files.some((f) => WHOLE_WORKSPACE.some((re) => re.test(f)))) return packages.map((p) => p.name).sort();
  const picked = new Set();
  for (const f of files) {
    const owner = ownerOf(f, packages);
    if (owner) picked.add(owner);
    if (READ_BY_APP_TESTS.some((re) => re.test(f)) && packages.some((p) => p.name === APP_CRATE)) picked.add(APP_CRATE);
  }
  return [...withDependents(picked, packages)].sort();
}

/** Crates du workspace d'après `cargo metadata` (dépendances internes seulement). */
export function workspacePackages(metadata) {
  const root = metadata.workspace_root;
  const names = new Set(metadata.packages.map((p) => p.name));
  return metadata.packages.map((p) => ({
    name: p.name,
    dir: path.relative(root, path.dirname(p.manifest_path)).split(path.sep).join('/'),
    deps: p.dependencies.map((d) => d.name).filter((n) => names.has(n)),
  }));
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  const files = readFileSync(0, 'utf8').split('\n').map((l) => l.trim()).filter(Boolean);
  const raw = execFileSync('cargo', ['metadata', '--no-deps', '--format-version', '1'], { encoding: 'utf8', maxBuffer: 64 << 20 });
  const crates = rustScope(files, workspacePackages(JSON.parse(raw)));
  if (crates.length) process.stdout.write(crates.join('\n') + '\n');
}
