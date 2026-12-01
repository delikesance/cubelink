// Description longue d'un modpack (texte du projet, chargé à la demande).
import { useEffect, useState } from "react";
import type { Services } from "../../services";

export function LongDescription({ services, id, project }: { services: Pick<Services, "instancesDescription">; id: string; project: string }) {
  const [state, setState] = useState<{ html: string | null; error: boolean } | null>(null);
  // Images de l'hébergeur introuvables (lien vers une page au lieu d'une image…) : masquées plutôt qu'une icône cassée.
  const hideBroken = (e: React.SyntheticEvent<HTMLDivElement>) => { if (e.target instanceof HTMLImageElement) e.target.hidden = true; };
  useEffect(() => {
    let alive = true;
    setState(null);
    services.instancesDescription(id).then(
      (html) => { if (alive) setState({ html, error: false }); },
      () => { if (alive) setState({ html: null, error: true }); },
    );
    return () => { alive = false; };
  }, [services, id, project]);
  if (state && !state.html && !state.error) return null;
  return state === null ? <p className="ipg-meta" role="status">Chargement de la description…</p>
    : state.error ? <p className="ipg-meta" role="status">Description complète indisponible pour le moment (hors ligne ?).</p>
    : <div className="ipg-prose" onErrorCapture={hideBroken} dangerouslySetInnerHTML={{ __html: state.html! }} />;
}
