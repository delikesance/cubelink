// Onglet Réglages d'un serveur de groupe : instance liée, arrière-plan, espace disque, quitter.
import { useState } from "react";
import type { HearthDetail, Instance, Services } from "../../services/types";
import { Select, Button } from "../../ui";
import { errText, fmtSize, plural } from "./format";
import type { Confirm } from "./ConfirmDialog";

export function Settings({ d, services, instances, ask, onError, exportWorld }: { d: HearthDetail; services: Services; instances: Instance[]; ask: (c: Confirm) => void; onError: (m: string) => void; exportWorld: (versionId?: string) => Promise<string> }) {
  const id = d.card.id;
  const [inst, setInst] = useState("");
  const pick = inst || d.card.instance_id || instances[0]?.id || "";
  const [exporting, setExporting] = useState(false);
  const [exported, setExported] = useState<string | null>(null);
  const canExport = !!d.card.instance_id && d.versions.some((v) => v.available);
  const exportNow = async () => {
    setExporting(true); setExported(null);
    try { setExported(await exportWorld()); }
    catch (e) { onError(errText(e)); }
    finally { setExporting(false); }
  };
  return (
    <div className="hearth-settings">
      <section className="hearth-block" aria-label="Modpack">
        <div className="hearth-block-head">
          <h2>Modpack</h2>
          <p className="hearth-meta">Instance utilisée sur ce PC : {d.settings.instance_name ?? "aucune"}. Les mods sont figés : une mise à jour doit être acceptée par le groupe.</p>
        </div>
        {instances.length > 0 && (
          <div className="hearth-add">
            <div className="cl-field">
              <Select aria-label="Instance à proposer" value={pick} onChange={setInst} options={instances.map((i) => ({ value: i.id, label: i.name }))} />
            </div>
            <Button
              variant="secondary"
              onClick={() => ask({
                title: "Proposer cette mise à jour ?", action: "Proposer au groupe",
                text: "La mise à jour du modpack n'est appliquée que si la majorité du groupe l'accepte.",
                run: () => services.hearthPackUpdate(id, pick),
              })}
            >Proposer la mise à jour au groupe</Button>
          </div>
        )}
      </section>
      <section className="hearth-block" aria-label="Monde solo">
        <div className="hearth-block-head">
          <h2>Monde solo</h2>
          <p className="hearth-meta">
            Récupère le monde du groupe, avec ton joueur, comme un monde solo de ton jeu : tu peux y jouer sans le groupe ou le garder avant de partir.
            C'est une copie : le groupe n'est pas touché, et un monde déjà exporté n'est jamais remplacé.
          </p>
        </div>
        <div className="hearth-add">
          <Button variant="secondary" loading={exporting} disabled={!canExport} onClick={() => { void exportNow(); }}>Exporter en monde solo</Button>
        </div>
        {!canExport && <p className="hearth-hint">{d.card.instance_id ? "Aucune version complète n'est sur ce PC pour l'instant." : "Choisis d'abord l'instance de ce groupe : l'export s'écrit dans ses mondes."}</p>}
        {exported && <p className="hearth-hint" role="status">{exported}</p>}
      </section>
      <section className="hearth-block" aria-label="Serveur">
        <div className="hearth-block-head">
          <h2>Serveur</h2>
          <p className="hearth-meta">
            Place prise sur ce disque : {fmtSize(d.settings.disk_bytes)}.
            {d.settings.outbox_pending > 0 && !d.settings.outbox_failed && ` ${plural(d.settings.outbox_pending, "version attend", "versions attendent")} d'être envoyée aux autres membres.`}
          </p>
          {d.settings.outbox_failed && <p className="hearth-meta" role="status">{d.settings.outbox_failed}</p>}
        </div>
        <label className="hearth-check">
          <input type="checkbox" checked={d.settings.keep_background} onChange={(e) => { services.hearthSetBackground(id, e.target.checked).catch((x: unknown) => onError(errText(x))); }} />
          <span>Garder le serveur ouvert quand mon jeu se ferme</span>
        </label>
        <p className="hearth-hint">Sans joueur pendant 30 minutes, le serveur s'arrête tout seul, même ouvert.</p>
      </section>
    </div>
  );
}
