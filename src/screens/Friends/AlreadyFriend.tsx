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

/** Code d'un ami déjà accepté : propose de le recontacter (ses adresses à jour viennent de la DHT), sans le retirer. */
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
        <p className="add-ok">Cubelink recontacte {refresh.name} : il apparaîtra en ligne dès qu'il répondra.</p>
      </div>
    );
  }
  return (
    <div className="add-sent add-sent-neutral">
      <p className="add-help">Déjà dans tes amis.</p>
      <p className="add-help">S'il n'apparaît pas en ligne alors que vous avez tous les deux Cubelink ouvert, Cubelink peut le recontacter tout de suite et chercher ses adresses à jour.</p>
      {refresh.step === "error" && <p className="add-error" role="alert">{refresh.message}</p>}
      <div className="add-sent-actions">
        <Button variant="secondary" onClick={() => { void run(); }} loading={refresh.step === "working"}>Le recontacter</Button>
      </div>
    </div>
  );
}
