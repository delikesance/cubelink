// Sections du menu des réglages et leurs icônes.
import { type ReactNode } from "react";

/** Icônes Iconoir du menu des réglages. */
export const SECTION_ICONS: Record<string, ReactNode> = {
  compte: <><path d="M5 20v-1a7 7 0 0 1 14 0v1" /><path d="M12 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8z" /></>,
  amis: <><path d="M1 20v-1a7 7 0 0 1 14 0v1M13 14a5 5 0 0 1 10 0v.5" /><path d="M8 12a4 4 0 1 0 0-8 4 4 0 0 0 0 8zM18 9a3 3 0 1 0 0-6 3 3 0 0 0 0 6z" /></>,
  reseau: <path d="M12 19.51l.01-.011M2 8c6-4.5 14-4.5 20 0M5 12c4-3 10-3 14 0M8.5 15.5c2.25-1.5 4.75-1.5 7 0" />,
  java: <path d="M17 11.6V15a6 6 0 0 1-6 6H9a6 6 0 0 1-6-6v-3.4a.6.6 0 0 1 .6-.6h12.8a.6.6 0 0 1 .6.6zM12 9c0-1 .714-3 3.571-3C18.43 6 18.43 3 18.43 3M8 9v-.5a2 2 0 0 1 2-2 2 2 0 0 0 2-2V4M16 14h2.5a2.5 2.5 0 0 0 0-5H17" />,
  stockage: <path d="M5 12v6s0 3 7 3 7-3 7-3v-6M5 6v6s0 3 7 3 7-3 7-3V6M12 3c7 0 7 3 7 3s0 3-7 3-7-3-7-3 0-3 7-3z" />,
  apropos: <path d="M12 11.5v5M12 7.51l.01-.011M12 22c5.523 0 10-4.477 10-10S17.523 2 12 2 2 6.477 2 12s4.477 10 10 10z" />,
};


export const SECTIONS = [
  { id: "compte", label: "Compte" },
  { id: "amis", label: "Amis" },
  { id: "reseau", label: "Réseau" },
  { id: "java", label: "Java" },
  { id: "stockage", label: "Stockage" },
  { id: "apropos", label: "À propos" },
] as const;
export type SectionId = (typeof SECTIONS)[number]["id"];
