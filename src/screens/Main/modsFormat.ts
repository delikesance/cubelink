// Aides de la liste des mods : durées, tailles, noms de fichiers, messages d'erreur.


// Retire le préfixe technique du backend (« introuvable : », « entrée invalide : »…).
export const errMsg = (e: unknown) => (e instanceof Error ? e.message : String(e)).replace(/^[a-zéèêàçùîô' -]{3,24}\s:\s+/, "");
export const isJar = (p: string) => /\.jar$/i.test(p);
export const baseName = (p: string) => p.split(/[\\/]/).pop() ?? p;
/** Délai pendant lequel une suppression reste annulable. */
export const UNDO_MS = 5000;
/** Durée d'affichage du résultat d'une correction (avec « Annuler la correction »). */
export const FIX_RESULT_MS = 30000;

export function formatSize(n: number): string {
  if (n >= 1_048_576) return `${(n / 1_048_576).toFixed(1).replace(".", ",")} Mo`;
  if (n >= 1024) return `${Math.round(n / 1024)} Ko`;
  return `${n} o`;
}
export const enabledName = (f: string) => f.replace(/\.disabled$/i, "");
