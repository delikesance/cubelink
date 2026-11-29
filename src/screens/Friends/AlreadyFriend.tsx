import { useState } from "react";
import { useServices } from "../../app/context";
import { Button } from "../../ui";

/** Reconnaît le refus « déjà ami » du backend (`ALREADY_FRIEND_MSG`) ou du service de démonstration. */
export function isAlreadyFriendError(message: string): boolean {
  return /déjà dans (vos amis|ta liste d'amis)/i.test(message);
}

type Refresh =
  | { step: "idle" }
  | { step: "working" }
  | { step: "done"; name: string }
  | { step: "error"; message: string };

function messageOf(e: unknown): string {
  const raw = e instanceof Error ? e.message : typeof e === "string" ? e : "";
  return raw || "La mise à jour a échoué. Réessaie dans un instant.";
}

/** Code d'un ami déjà accepté : propose de reprendre ses adresses actuelles (sans le retirer puis le rajouter). */
export default function AlreadyFriend({ code }: { code: string }) {
  const services = useServices();
  const [refresh, setRefresh] = useState<Refresh>({ step: "idle" });

  const run = async () => {
    setRefresh({ step: "working" });
    try {
      setRefresh({ step: "done", name: await services.friendRefreshFromCode(code) });
    } catch (e) {
      setRefresh({ step: "error", message: messageOf(e) });
    }
  };

  if (refresh.step === "done") {
    return (
      <div className="add-sent" role="status">
        <p className="add-ok">Adresses de {refresh.name} mises à jour : Cubelink le recontacte.</p>
      </div>
    );
  }
  return (
    <div className="add-sent add-sent-neutral">
      <p className="add-help">Déjà dans tes amis.</p>
      <p className="add-help">S'il n'apparaît pas en ligne alors que vous avez tous les deux Cubelink ouvert, ses adresses ont peut-être changé : ce code récent permet de les reprendre.</p>
      {refresh.step === "error" && <p className="add-error" role="alert">{refresh.message}</p>}
      <div className="add-sent-actions">
        <Button variant="secondary" onClick={() => { void run(); }} loading={refresh.step === "working"}>Mettre à jour ses adresses</Button>
      </div>
    </div>
  );
}
