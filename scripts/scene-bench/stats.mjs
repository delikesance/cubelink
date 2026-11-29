// Statistiques de fluidité à partir des journaux MangoHud (temps d'image en millisecondes).

/** Temps d'image (ms) d'un CSV MangoHud : lignes qui suivent l'en-tête commençant par `fps,frametime`. */
export function parseMangoHudCsv(text) {
  const lines = text.trim().split('\n');
  const header = lines.findIndex((l) => l.startsWith('fps,'));
  if (header < 0) throw new Error("CSV MangoHud sans en-tête fps,frametime");
  const col = lines[header].split(',').indexOf('frametime');
  if (col < 0) throw new Error("CSV MangoHud sans en-tête fps,frametime");
  return lines
    .slice(header + 1)
    .map((l) => Number.parseFloat(l.split(',')[col]))
    .filter((v) => Number.isFinite(v) && v > 0);
}

const round1 = (v) => Math.round(v * 10) / 10;
const percentile = (sorted, p) => sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * p))];

/**
 * Moyenne (images/s), centiles 99 et 99,9 (ms) et part des images « en retard » : plus de 1,5 fois la période de
 * rafraîchissement `refreshHz` (une image affichée deux fois à l'écran).
 */
export function frameStats(frametimes, refreshHz) {
  if (!frametimes.length) throw new Error('aucune image enregistrée');
  const sorted = [...frametimes].sort((a, b) => a - b);
  const mean = sorted.reduce((a, b) => a + b, 0) / sorted.length;
  const lateLimit = (1000 / refreshHz) * 1.5;
  const late = sorted.filter((t) => t > lateLimit).length;
  return {
    frames: sorted.length,
    fps: round1(1000 / mean),
    meanMs: round1(mean),
    p99Ms: round1(percentile(sorted, 0.99)),
    p999Ms: round1(percentile(sorted, 0.999)),
    latePct: round1((late / sorted.length) * 100),
  };
}
