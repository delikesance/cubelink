// Boîte de confirmation des actions irréversibles sur un serveur de groupe.
import { useState } from "react";
import { Button } from "../../ui";
import { Modal } from "../Main/Modal";
import { errText } from "./format";

/** `run` peut rendre une seconde confirmation à enchaîner (elle remplace celle-ci au lieu de la fermer). */
export interface Confirm {
  title: string; text: string; action: string; danger?: boolean; busyText?: string;
  /** Avant de perdre le monde de ce PC : propose de l'exporter en solo d'abord (sans changer l'action de la boîte). */
  exportFirst?: boolean;
  run: () => Promise<void | Confirm>;
}

/** Boîte de confirmation d'une action qu'on ne peut pas défaire d'un clic. */
export function ConfirmDialog({ c, onClose, exporter }: { c: Confirm; onClose: (next?: Confirm) => void; exporter?: () => Promise<string> }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [exporting, setExporting] = useState(false);
  const [exported, setExported] = useState<string | null>(null);
  const exportNow = async () => {
    if (!exporter) return;
    setExporting(true);
    setError(null);
    try { setExported(await exporter()); }
    catch (e) { setError(errText(e)); }
    finally { setExporting(false); }
  };
  const go = async () => {
    setBusy(true);
    try { const next = await c.run(); setBusy(false); setError(null); onClose(next ?? undefined); }
    catch (e) { setError(errText(e)); setBusy(false); }
  };
  return (
    <Modal title={c.title} role="alertdialog" onClose={() => onClose()}>
      <p className="home-modal-text" role={busy && c.busyText ? "status" : undefined}>{busy && c.busyText ? c.busyText : c.text}</p>
      {c.exportFirst && exporter && (
        <div className="hearth-export">
          <p className="hearth-hint">Tu peux d'abord exporter le monde en solo : il reste dans les mondes de ton jeu, même après.</p>
          {exported ? <p className="hearth-hint" role="status">{exported}</p> : (
            <Button variant="secondary" loading={exporting} disabled={busy} onClick={() => { void exportNow(); }}>Exporter en monde solo</Button>
          )}
        </div>
      )}
      {error && <p className="hearth-err" role="alert">{error}</p>}
      <div className="home-modal-foot">
        <Button variant="secondary" data-autofocus onClick={() => onClose()}>Annuler</Button>
        <Button variant={c.danger ? "danger" : "primary"} loading={busy} onClick={() => { void go(); }}>{c.action}</Button>
      </div>
    </Modal>
  );
}
