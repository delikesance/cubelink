// Bandeaux de l'accueil : échec de lancement, erreur d'action, jeu non préparé après import, mods introuvables.
import type { Instance } from "../../services/types";
import { Button, ICONS, Icon } from "../../ui";
import type { useShell } from "../../app/context";

interface HomeNoticesProps {
  failedId: string | null | undefined;
  failMsg: string;
  failInst: Instance | undefined;
  navigate: ReturnType<typeof useShell>["navigate"];
  onIgnoreFail: () => void;
  actionError: string | null;
  deferred: string | null;
  onIgnoreDeferred: () => void;
  warning: string[] | null;
  onIgnoreWarning: () => void;
  hasInstances: boolean;
}

export function HomeNotices({ failedId, failMsg, failInst, navigate, onIgnoreFail, actionError, deferred, onIgnoreDeferred, warning, onIgnoreWarning, hasInstances }: HomeNoticesProps) {
  return (
    <>
      {failedId && (
        <div className="home-fail enter" role="alert">
          <span className="home-fail-ic" aria-hidden="true"><Icon d={ICONS.alert} size={20} /></span>
          <div className="home-fail-txt">
            <div className="t">Échec du lancement{failInst ? ` de ${failInst.name}` : ""}</div>
            {failMsg && <div className="m">{failMsg}</div>}
          </div>
          <Button variant="secondary" onClick={() => navigate("instance", { id: failedId, tab: "logs" })}>Voir les logs</Button>
          <Button variant="secondary" onClick={onIgnoreFail}>Ignorer</Button>
        </div>
      )}
      {actionError && <p className="home-err" role="alert">{actionError}</p>}
      {deferred && hasInstances && (
        <div className="home-warn enter" role="status">
          <span>
            Modpack ajouté, mais le jeu n'a pas pu être préparé ({deferred}). Il sera téléchargé au premier lancement.
          </span>
          <Button variant="secondary" onClick={onIgnoreDeferred}>Ignorer</Button>
        </div>
      )}
      {warning && hasInstances && (
        <div className="home-warn enter" role="status">
          <span>
            Import terminé, mais {warning.length} mod{warning.length > 1 ? "s" : ""} introuvable{warning.length > 1 ? "s" : ""} :{" "}
            {warning.slice(0, 5).join(", ")}{warning.length > 5 ? `… (+${warning.length - 5})` : ""}.
          </span>
          <Button variant="secondary" onClick={onIgnoreWarning}>Ignorer</Button>
        </div>
      )}
    </>
  );
}
