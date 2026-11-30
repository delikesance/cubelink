import { test } from 'node:test';
import assert from 'node:assert/strict';
import { freeDisplay } from './compositor.mjs';

test('premier affichage X libre : saute ceux qui ont un socket ou un verrou', () => {
  const taken = new Set(['/tmp/.X11-unix/X40', '/tmp/.X41-lock']);
  assert.equal(freeDisplay((p) => taken.has(p)), ':42');
});
