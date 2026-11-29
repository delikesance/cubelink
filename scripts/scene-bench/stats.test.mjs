import { test } from 'node:test';
import assert from 'node:assert/strict';
import { parseMangoHudCsv, frameStats } from './stats.mjs';

const CSV = [
  'os,cpu,gpu,ram,kernel,driver,cpuscheduler',
  'Linux,cpu,gpu,32,7.2,nvidia,powersave',
  'SYSTEM INFO',
  'fps,frametime,cpu_load,gpu_load',
  '60.0,16.6,10,50',
  '60.0,16.8,10,50',
  '30.0,33.4,10,50',
  '60.0,16.7,10,50',
].join('\n');

test('lit les temps d\'image après l\'en-tête MangoHud', () => {
  assert.deepEqual(parseMangoHudCsv(CSV), [16.6, 16.8, 33.4, 16.7]);
});

test('refuse un fichier sans en-tête fps,frametime', () => {
  assert.throws(() => parseMangoHudCsv('a,b\n1,2'), /en-tête/);
});

test('statistiques : moyenne, centiles et images en retard au regard du rafraîchissement', () => {
  const s = frameStats([16.6, 16.8, 33.4, 16.7], 60);
  assert.equal(s.frames, 4);
  assert.equal(s.fps, 47.9);
  assert.equal(s.p99Ms, 33.4);
  // une image sur quatre dépasse 1,5 fois la période (25 ms à 60 Hz)
  assert.equal(s.latePct, 25);
});

test('aucune image : erreur explicite', () => {
  assert.throws(() => frameStats([], 60), /aucune image/);
});
