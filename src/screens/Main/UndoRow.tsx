// Ligne « annuler » affichée après le retrait d'un mod.
import { useEffect, useState } from "react";
import { Button } from "../../ui";
import { UNDO_MS } from "./modsFormat";

/** Ligne « retiré, annuler (5 s) » affichée pendant le délai d'annulation. */
export function UndoRow({ file, onUndo }: { file: string; onUndo: () => void }) {
  const [left, setLeft] = useState(Math.round(UNDO_MS / 1000));
  useEffect(() => {
    const t = setInterval(() => setLeft((s) => Math.max(0, s - 1)), 1000);
    return () => clearInterval(t);
  }, []);
  return (
    <li className="dr-undo enter" role="status">
      <span className="dr-undo-txt">« {file} » retiré.</span>
      <Button variant="secondary" onClick={onUndo}>Annuler ({left} s)</Button>
    </li>
  );
}
