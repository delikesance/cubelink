// Valeurs et règles de validation des réglages : mémoire, raccourci global, chemin Java.
import type { Settings as BaseSettings } from "../../services/types";

export type SettingsData = BaseSettings;

export const RAM_MIN_MB = 512;
export const RAM_MAX_MB = 65536;
/** Valeur « Automatique » de la mémoire par défaut : calculée au lancement selon le PC et le nombre de mods. */
export const RAM_AUTO_MB = 0;
/** Valeur proposée quand on quitte « Automatique » sans valeur manuelle connue. */
export const RAM_MANUAL_START_MB = 4096;
/** Au-delà de cette part de la RAM du PC, une valeur manuelle fait ralentir Windows : on prévient (sans bloquer). */
export const RAM_WARN_SHARE = 0.75;

/** « 16 Go », « 7,5 Go » : arrondi au dixième. */
export function gbLabel(mb: number): string {
  return `${Math.round((mb / 1024) * 10) / 10} Go`.replace(".", ",");
}

/** Message d'erreur en français ou null. */
export function validateRam(mb: number): string | null {
  if (!Number.isInteger(mb) || mb < RAM_MIN_MB || mb > RAM_MAX_MB) {
    return `La mémoire doit être comprise entre ${RAM_MIN_MB} et ${RAM_MAX_MB} Mo.`;
  }
  return null;
}

export const DEFAULT_HOTKEY = "Ctrl+Shift+C";
const HOTKEY_MODS = ["ctrl", "control", "alt", "shift", "super", "cmd", "command", "meta", "win", "cmdorctrl", "commandorcontrol"];

/** Raccourci global du type « Ctrl+Shift+C » : au moins un modificateur et une seule touche. Message en français ou null. */
export function validateHotkey(value: string): string | null {
  const parts = value.split("+").map((p) => p.trim());
  if (value.trim() === "") return "Indique un raccourci, par exemple Ctrl+Shift+C.";
  if (parts.some((p) => p === "")) return "Raccourci invalide : écris les touches séparées par « + », par exemple Ctrl+Shift+C.";
  const mods = parts.filter((p) => HOTKEY_MODS.includes(p.toLowerCase()));
  const keys = parts.filter((p) => !HOTKEY_MODS.includes(p.toLowerCase()));
  if (keys.length !== 1) return "Le raccourci doit contenir exactement une touche (lettre, chiffre, F1 à F24…).";
  if (mods.length === 0) return "Ajoute au moins un modificateur (Ctrl, Alt ou Maj) pour ne pas gêner la frappe.";
  if (!/^([a-z0-9]|f([1-9]|1\d|2[0-4])|space|tab|enter|escape|esc|backspace|delete|insert|home|end|pageup|pagedown|up|down|left|right|arrow(up|down|left|right))$/i.test(keys[0])) {
    return `Touche « ${keys[0]} » non reconnue.`;
  }
  return null;
}

/** Chemin Java facultatif : vide accepté, sinon sans saut de ligne ni caractères interdits. */
export function validateJavaPath(path: string): string | null {
  const p = path.trim();
  if (!p) return null;
  if (/[\r\n"<>|]/.test(p)) return "Le chemin de Java contient des caractères invalides.";
  return null;
}
