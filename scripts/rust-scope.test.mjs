// Tests de scripts/rust-scope.mjs : quelles crates du workspace vérifier pour un ensemble de fichiers modifiés.
// Lancer : node --test scripts/rust-scope.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { rustScope } from './rust-scope.mjs';

// Graphe réel du dépôt : cubelink dépend des trois autres, p2p de core ; host est indépendant.
const PACKAGES = [
  { name: 'cubelink-core', dir: 'core', deps: [] },
  { name: 'cubelink-p2p', dir: 'p2p', deps: ['cubelink-core'] },
  { name: 'cubelink-host', dir: 'host', deps: [] },
  { name: 'cubelink', dir: 'src-tauri', deps: ['cubelink-core', 'cubelink-p2p', 'cubelink-host'] },
];
const ALL = ['cubelink', 'cubelink-core', 'cubelink-host', 'cubelink-p2p'];

test('aucun fichier Rust : aucune crate', () => {
  assert.deepEqual(rustScope(['src/App.tsx', 'docs/hearth.md', 'README.md'], PACKAGES), []);
});

test('une feuille du graphe : elle seule', () => {
  assert.deepEqual(rustScope(['src-tauri/src/hearth.rs'], PACKAGES), ['cubelink']);
});

test('une crate du milieu : elle et ses dépendants, pas ses voisines', () => {
  assert.deepEqual(rustScope(['p2p/src/tunnel.rs'], PACKAGES), ['cubelink', 'cubelink-p2p']);
});

test('core : ses dépendants transitifs, pas host', () => {
  assert.deepEqual(rustScope(['core/build.rs'], PACKAGES), ['cubelink', 'cubelink-core', 'cubelink-p2p']);
});

test('Cargo.lock, Cargo.toml racine, toolchain ou .cargo : tout', () => {
  for (const f of ['Cargo.lock', 'Cargo.toml', 'rust-toolchain.toml', '.cargo/config.toml']) {
    assert.deepEqual(rustScope([f], PACKAGES), ALL, f);
  }
});

test('contrats et liaisons TypeScript : le test des liaisons de cubelink', () => {
  assert.deepEqual(rustScope(['docs/contrats.md'], PACKAGES), ['cubelink']);
  assert.deepEqual(rustScope(['src/services/bindings.ts'], PACKAGES), ['cubelink']);
});

test('tests-fixtures (faux serveurs des tests de cubelink) : cubelink', () => {
  assert.deepEqual(rustScope(['tests-fixtures/browse/server.mjs'], PACKAGES), ['cubelink']);
});

test('.config/ (profils nextest) : tout', () => {
  assert.deepEqual(rustScope(['.config/nextest.toml'], PACKAGES), ALL);
});

test("le préfixe d'un dossier ne suffit pas : core-x n'est pas core", () => {
  assert.deepEqual(rustScope(['core-x/src/lib.rs'], PACKAGES), []);
});
