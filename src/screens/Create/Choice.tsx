// Carte de choix du premier écran de création (icône, titre, texte).
import { type ReactNode } from "react";

export function Choice({ icon, title, text, disabled, onClick }: { icon: ReactNode; title: string; text: string; disabled?: boolean; onClick: () => void }) {
  return (
    <button type="button" className="cl-card cl-card-i create-choice enter" disabled={disabled} onClick={onClick}>
      <span className="create-choice-ic" aria-hidden="true">{icon}</span>
      <strong>{title}</strong>
      <span className="create-choice-tx">{text}</span>
    </button>
  );
}
