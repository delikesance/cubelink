import { test } from 'node:test';
import assert from 'node:assert/strict';
import { assignShards, listSpecs, DEFAULT_SECONDS } from './shards.mjs';

test('chaque fichier de la suite est dans exactement un morceau', () => {
  const specs = listSpecs();
  assert.ok(specs.length > 10, 'fichiers trouvés');
  const all = assignShards(specs, 4).flatMap((s) => s.files);
  assert.deepEqual([...all].sort(), specs);
});

test('les longs fichiers ne s\'entassent plus dans un même morceau', () => {
  const d = { a: 100, b: 90, c: 80, d: 70, e: 10, f: 10, g: 10, h: 10 };
  const shards = assignShards(Object.keys(d).map((k) => `${k}.spec.ts`), 4, d);
  assert.deepEqual(shards.map((s) => s.load), [100, 100, 90, 90]);
});

test('un fichier inconnu des durées est quand même placé, avec la durée par défaut', () => {
  const shards = assignShards(['nouveau.spec.ts', 'x.spec.ts'], 2, { x: 5 });
  assert.deepEqual(shards.map((s) => [s.load, s.files]), [[DEFAULT_SECONDS, ['nouveau.spec.ts']], [5, ['x.spec.ts']]]);
});

test('la répartition est déterministe et les morceaux restent proches', () => {
  const specs = listSpecs();
  const a = assignShards(specs, 4);
  assert.deepEqual(a, assignShards([...specs].reverse(), 4));
  const loads = a.map((s) => s.load);
  assert.ok(Math.max(...loads) - Math.min(...loads) <= 120, `charges : ${loads}`);
});

test('nombre de morceaux invalide refusé', () => {
  assert.throws(() => assignShards(['a.spec.ts'], 0));
});
