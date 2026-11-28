// Tests de scripts/ci-plan.mjs : quels jobs de la CI un ensemble de fichiers modifiés réveille.
// Lancer : node --test scripts/ci-plan.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { classify, toOutputs, ALL } from './ci-plan.mjs';

const only = (over) => ({ rust: false, front: false, e2e: false, agent: false, deps: false, ...over });

test('doc seule : rien à vérifier', () => {
  assert.deepEqual(classify(['docs/release.md', 'README.md', 'LICENSE', '.claude/settings.json', 'AGENTS.md']), only({}));
});

test('docs/contrats.md est lu par le test des liaisons Rust', () => {
  assert.deepEqual(classify(['docs/contrats.md']), only({ rust: true, e2e: true }));
});

test('front seul : front et E2E, pas de Rust', () => {
  assert.deepEqual(classify(['src/screens/Main/index.tsx', 'package.json']), only({ front: true, e2e: true }));
});

test('bindings.ts : front et Rust (le test des liaisons le compare au code Rust)', () => {
  assert.deepEqual(classify(['src/services/bindings.ts']), only({ front: true, rust: true, e2e: true }));
});

test('Rust : Rust et E2E ; un Cargo.toml ou Cargo.lock réveille aussi cargo deny', () => {
  assert.deepEqual(classify(['p2p/src/tunnel.rs']), only({ rust: true, e2e: true }));
  assert.deepEqual(classify(['core/Cargo.toml']), only({ rust: true, e2e: true, deps: true }));
  assert.deepEqual(classify(['Cargo.lock']), only({ rust: true, e2e: true, deps: true }));
  assert.deepEqual(classify(['deny.toml']), only({ rust: true, e2e: true, deps: true }));
});

test("agent LAN : son job Java 8 et le Rust (le jar est embarqué)", () => {
  assert.deepEqual(classify(['core/resources/lan-agent/src/Agent.java']), only({ agent: true, rust: true, e2e: true }));
});

test('E2E seuls : seulement les E2E', () => {
  assert.deepEqual(classify(['e2e/18-invites-overlay.spec.ts']), only({ e2e: true }));
});

test('workflow, script ou fichier inconnu : tout, par prudence', () => {
  for (const f of ['.github/workflows/ci.yml', 'scripts/ci-apt.sh', 'packaging/nix/package.nix', '.config/nextest.toml', 'quelquechose']) {
    assert.deepEqual(classify([f]), ALL, f);
  }
});

test('liste vide (changements inconnus) : tout', () => {
  assert.deepEqual(classify([]), ALL);
});

test('sortie GitHub : une ligne clé=valeur par job', () => {
  assert.equal(toOutputs(only({ rust: true })), 'rust=true\nfront=false\ne2e=false\nagent=false\ndeps=false\n');
});
