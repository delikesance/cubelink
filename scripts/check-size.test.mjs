// Tests de scripts/check-size.mjs : plafond de lignes par fichier et budget des fichiers hérités trop longs.
// Lancer : node --test scripts/check-size.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { LIMIT, check, tighten, isCode, lineCount } from './check-size.mjs';

const sizes = (entries) => new Map(entries);

test('un fichier sous le plafond passe sans budget', () => {
  assert.deepEqual(check(sizes([['a.rs', LIMIT]]), {}), { errors: [], stale: [] });
});

test('un nouveau fichier au-dessus du plafond est refusé', () => {
  const { errors } = check(sizes([['a.rs', LIMIT + 1]]), {});
  assert.equal(errors.length, 1);
  assert.match(errors[0], /a\.rs/);
});

test('un fichier du budget peut rester à sa taille mais pas grossir', () => {
  assert.deepEqual(check(sizes([['a.rs', 900]]), { 'a.rs': 900 }).errors, []);
  assert.equal(check(sizes([['a.rs', 901]]), { 'a.rs': 900 }).errors.length, 1);
});

test('un fichier du budget qui a rétréci, disparu ou repassé sous le plafond rend le budget à resserrer', () => {
  const { errors, stale } = check(sizes([['a.rs', 800], ['b.rs', 300]]), { 'a.rs': 900, 'b.rs': 500, 'c.rs': 600 });
  assert.deepEqual(errors, []);
  assert.deepEqual(stale.sort(), ['a.rs', 'b.rs', 'c.rs']);
});

test('resserrer baisse les budgets, retire les fichiers revenus sous le plafond, n\'ajoute jamais rien', () => {
  const next = tighten(sizes([['a.rs', 800], ['b.rs', 300], ['d.rs', 2000]]), { 'a.rs': 900, 'b.rs': 500, 'c.rs': 600 });
  assert.deepEqual(next, { 'a.rs': 800 });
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
