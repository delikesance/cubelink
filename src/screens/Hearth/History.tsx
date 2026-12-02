// Onglet Historique d'un serveur de groupe : versions, restauration, export et bifurcations.
import { useState } from "react";
import type { HearthDetail, Services } from "../../services/types";
import { Button } from "../../ui";
import { errText, fmtDate, fmtPlayed, fmtSize } from "./format";
import type { Confirm } from "./ConfirmDialog";

export function History({ d, services, ask, exportWorld, playFrom }: { d: HearthDetail; services: Services; ask: (c: Confirm) => void; exportWorld: (versionId?: string) => Promise<string>; playFrom: (versionId: string) => void }) {
  const [exporting, setExporting] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState<string | null>(null);
  const exportRow = async (versionId: string) => {
    setExporting(versionId); setError(null); setDone(null);
    try { setDone(await exportWorld(versionId)); }
    catch (e) { setError(errText(e)); }
    finally { setExporting(null); }
  };
  // Jouer depuis une ancienne version : possible seulement avec l'instance du groupe et sans fourche ni partie en cours.
  const canPlayFrom = d.card.can_host && (d.card.state === "idle" || d.card.state === "blocked") && d.fork.length === 0;
  const KIND = { session: "Partie", checkpoint: "Point de reprise", restore: "Restauration" } as const;
  if (d.versions.length === 0) return <p className="hearth-empty">Aucune version pour l'instant : la première apparaîtra à la fin d'une partie.</p>;
  return (
    <>
    {done && <p className="hearth-hint" role="status">{done}</p>}
    {error && <p className="hearth-err" role="alert">{error}</p>}
    <ul className="hearth-rows" aria-label="Versions du monde">
      {d.versions.map((v) => (
        <li key={v.id} className="hearth-row">
          <span className="hearth-row-txt">
            <strong>Version {v.number} · {KIND[v.kind]}{v.is_head ? " · actuelle" : ""}</strong>
            <span className="hearth-meta">
              {v.author_name} · {fmtDate(v.created_at)} · {fmtPlayed(v.played_secs)} de jeu · {fmtSize(v.total_size)}
              {v.side_branch ? " · mise de côté" : ""}
              {!v.is_head && !v.available ? " · contenu libéré de ce PC" : ""}
            </span>
          </span>
          {!v.is_head && v.available && (
            <Button
              variant="secondary" aria-label={`Restaurer la version ${v.number}`}
              onClick={() => ask({
                title: `Restaurer la version ${v.number} ?`, action: "Restaurer",
                text: "Le monde du groupe redevient celui de cette version. Les versions plus récentes restent dans l'historique.",
                run: () => services.hearthRestore(d.card.id, v.id),
              })}
            >Restaurer</Button>
          )}
          {!v.is_head && v.available && canPlayFrom && (
            <Button
              variant="secondary" aria-label={`Jouer depuis la version ${v.number}`}
              onClick={() => ask({
                title: `Jouer depuis la version ${v.number} ?`, action: "Jouer depuis cette version",
                text: `Le serveur démarre sur ton PC avec le monde de la version ${v.number}, pas la dernière. Le groupe aura alors deux versions du monde : la tienne, partie de la n° ${v.number}, et la dernière. Vous choisirez laquelle garder depuis cette page, et l'autre reste dans l'historique.`,
                run: async () => { playFrom(v.id); },
              })}
            >Jouer depuis cette version</Button>
          )}
          {v.available && d.card.instance_id && (
            <Button variant="secondary" aria-label={`Exporter la version ${v.number} en monde solo`} loading={exporting === v.id} onClick={() => { void exportRow(v.id); }}>Exporter</Button>
          )}
        </li>
      ))}
    </ul>
    </>
  );
}
