import { useEffect, useState } from "react";
import { Button, Card, ProgressBar } from "../../ui";
import { useServices } from "../../app/context";
import { openExternal } from "../../app/externalLinks";
import { useUpdateState } from "../../app/useUpdateState";
import { checkedAgo } from "./checkedAgo";

function messageOf(e: unknown): string {
  if (e instanceof Error && e.message) return e.message;
  if (typeof e === "string" && e) return e;
  return "L'opération a échoué. Réessaie dans un instant.";
}

/** Section « Mise à jour » : version installée, vérification manuelle, état du téléchargement. */
export function UpdateSection() {
  const services = useServices();
  const st = useUpdateState(services);
  const [err, setErr] = useState("");
  // L'âge du dernier contrôle se rafraîchit à la minute près.
  const [now, setNow] = useState(() => Date.now() / 1000);
  // Une erreur de clic ne survit pas au changement d'état (téléchargement lancé, prêt…).
  useEffect(() => { setErr(""); }, [st?.phase]);
  useEffect(() => { const t = setInterval(() => setNow(Date.now() / 1000), 60_000); return () => clearInterval(t); }, []);
  const phase = st?.phase ?? "idle";
  const busy = phase === "checking" || phase === "downloading";
  const v = st?.version ?? "";
  const pct = st?.total ? (st.downloaded / st.total) * 100 : null;

  const check = () => { setErr(""); services.updateCheck().catch((e) => setErr(messageOf(e))); };
  const download = () => { setErr(""); services.updateDownload().catch((e) => setErr(messageOf(e))); };
  const install = () => { setErr(""); services.updateInstall().catch((e) => setErr(messageOf(e))); };

  let text = "Aucune vérification effectuée pour l'instant.";
  if (phase === "checking") text = "Recherche en cours…";
  else if (phase === "up_to_date") text = st?.last_checked ? `Cubelink est à jour. ${checkedAgo(st.last_checked, now)}.` : "Cubelink est à jour.";
  else if (phase === "managed_by_store") text = "Les mises à jour passent par le Microsoft Store.";
  else if (phase === "available") text = `Nouvelle version ${v} disponible. ${st?.message ?? ""}`.trim();
  else if (phase === "downloading") text = `Téléchargement de la version ${v}…`;
  else if (phase === "ready") text = `Version ${v} prête à installer.`;
  else if (phase === "available_manual") text = `Nouvelle version ${v} disponible. ${st?.message ?? ""}`.trim();
  else if (phase === "error") text = st?.message || "La vérification a échoué.";

  return (
    <Card as="section" aria-label="Mise à jour" className="set-list">
      <div className="set-row">
        <div className="set-txt">
          <b>Mise à jour</b>
          <span>Version installée&nbsp;: {st?.current ?? "…"}</span>
          <span role="status" aria-live="polite" className={phase === "error" || err || (phase === "available" && st?.message) ? "set-error" : undefined}>{err || text}</span>
          {phase === "downloading" && <ProgressBar value={pct} label="Téléchargement de la mise à jour" showValue />}
        </div>
        {/* Une version est déjà trouvée (proposée, en téléchargement ou prête) : chercher à nouveau n'apporterait rien ; sous le Store, il n'y a rien à chercher. */}
        {phase === "available_manual" ? <Button onClick={() => openExternal(st?.url || "https://github.com/delikesance/cubelink/releases/latest")}>Voir la release</Button>
          : phase === "available" ? <Button onClick={download}>Télécharger la mise à jour</Button>
          : phase === "ready" ? <Button onClick={install}>Redémarrer et installer</Button>
          : phase !== "downloading" && phase !== "managed_by_store" && <Button variant="secondary" disabled={busy} onClick={check}>Chercher une mise à jour</Button>}
      </div>
    </Card>
  );
}
