import { useEffect, useState } from "react";
import { Button } from "../ui";
import type { Services, UpdateState } from "../services/types";
import { useHearthCards } from "./useHearth";
import { useUpdateState } from "./useUpdateState";

type BannerStage = "offer" | "downloading" | "ready";

/** Étape affichée par la bannière, ou `null` : rien à montrer. */
function stageOf(st: UpdateState | null): BannerStage | null {
  if (st?.phase === "available") return "offer";
  if (st?.phase === "downloading") return "downloading";
  if (st?.phase === "ready") return "ready";
  return null;
}

function errorText(e: unknown, fallback: string): string {
  return e instanceof Error ? e.message : typeof e === "string" ? e : fallback;
}

/**
 * Carte flottante discrète (en bas, ne pousse pas le contenu). Une version trouvée est d'abord PROPOSÉE : rien n'est
 * téléchargé sans clic sur « Télécharger ». Puis progression, puis « Redémarrer et installer ».
 */
export function UpdateBanner({ services }: { services: Services }) {
  const st = useUpdateState(services);
  const [dismissed, setDismissed] = useState<string | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const cards = useHearthCards(services);
  const hosting = (cards ?? []).some((c) => c.state === "hosting");
  const version = st?.version ?? "";
  const stage = stageOf(st);
  // « Plus tard » masque l'étape en cours pour cette version ; l'étape suivante (prête) se montre de nouveau.
  const key = `${version}:${stage === "ready" ? "ready" : "offer"}`;
  useEffect(() => { setError(""); setBusy(false); }, [version, st?.phase]);
  if (!stage || dismissed === key) return null;

  const run = (action: () => Promise<unknown>, fallback: string) => {
    setError("");
    // L'arrêt d'un serveur de groupe peut durer : le bouton reste grisé jusqu'au redémarrage (ou jusqu'au refus).
    setBusy(true);
    action().catch((e) => { setError(errorText(e, fallback)); setBusy(false); });
  };
  const pct = st?.total ? Math.round((st.downloaded / st.total) * 100) : null;
  const title = stage === "offer" ? `Mise à jour ${version} disponible` : stage === "downloading" ? `Mise à jour ${version}` : `Mise à jour${version ? ` ${version}` : ""} prête`;
  let text = "";
  if (stage === "offer") text = st?.message || "Télécharge-la quand tu veux : rien n'est téléchargé sans ton accord.";
  else if (stage === "downloading") text = pct === null ? "Téléchargement…" : `Téléchargement… ${pct} %`;
  else if (busy && hosting) text = "Arrêt du serveur de groupe, monde publié…";
  else if (hosting) text = "Redémarre Cubelink pour l'installer. Le serveur de ton groupe sera arrêté proprement et le monde publié.";
  else text = "Redémarre Cubelink pour l'installer (quelques secondes).";

  return (
    <div className="update-banner" role="region" aria-label="Mise à jour">
      <span className="update-banner-ico" aria-hidden="true">
        <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round"><path d="M12 3v12m0 0-4-4m4 4 4-4M5 21h14" /></svg>
      </span>
      <div className="update-banner-body">
        <strong className="update-banner-title">{title}</strong>
        <span className={`update-banner-txt${error || (stage === "offer" && st?.message) ? " is-error" : ""}`} role="status">{error || text}</span>
      </div>
      <div className="update-banner-actions">
        <Button variant="secondary" onClick={() => setDismissed(key)}>Plus tard</Button>
        {stage === "offer" && <Button onClick={() => run(() => services.updateDownload(), "Le téléchargement n'a pas pu démarrer.")} loading={busy}>Télécharger</Button>}
        {stage === "ready" && <Button onClick={() => run(() => services.updateInstall(), "L'installation a échoué.")} loading={busy}>Redémarrer et installer</Button>}
      </div>
    </div>
  );
}
