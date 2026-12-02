// Tests de scripts/check-size.mjs : plafond de lignes par fichier de code.
// Lancer : node --test scripts/check-size.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { LIMIT, oversized, isCode, lineCount } from './check-size.mjs';

test('un fichier au plafond passe', () => {
  assert.deepEqual(oversized(new Map([['a.rs', LIMIT]])), []);
});

test('un fichier au-dessus du plafond est signalé avec sa taille', () => {
  const errors = oversized(new Map([['a.rs', LIMIT + 1], ['b.rs', 10]]));
  assert.equal(errors.length, 1);
  assert.match(errors[0], /a\.rs : 401 lignes/);
});

test('seuls les fichiers de code non générés comptent', () => {
  assert.ok(isCode('core/src/lib.rs'));
  assert.ok(isCode('src/app/shell.tsx'));
  assert.ok(isCode('scripts/verify.sh'));
  assert.ok(!isCode('src/services/bindings.ts'));
  assert.ok(!isCode('docs/hearth.md'));
  assert.ok(!isCode('Cargo.lock'));
});

test('le décompte de lignes suit wc -l', () => {
  assert.equal(lineCount(''), 0);
  assert.equal(lineCount('a\nb\n'), 2);
  assert.equal(lineCount('a\nb'), 2);
});
