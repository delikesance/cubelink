// Onglet Membres d'un serveur de groupe : liste, invitations, retrait et vote.
import { useState } from "react";
import { useAccounts } from "../../app/useAccounts";
import type { FriendWithPresence, HearthDetail, Services } from "../../services/types";
import { Select, Button, Icon, ICONS } from "../../ui";
import { Avatar } from "../Friends/Avatar";
import { errText, plural } from "./format";
import type { Confirm } from "./ConfirmDialog";
import { Proposals } from "./Proposals";

const SYNC_LABEL = { ok: "À jour", behind: "En retard", unknown: "Pas encore vérifié" } as const;

export function Members({ d, services, friends, ask, onError, leave }: { d: HearthDetail; services: Services; friends: FriendWithPresence[]; ask: (c: Confirm) => void; onError: (m: string) => void; leave: () => void }) {
  const id = d.card.id;
  // Ma tête : le skin de MON compte actif (le libellé « Toi » n'est pas mon pseudo). Compte hors ligne : tête générée.
  const { state: accounts } = useAccounts(services);
  const active = accounts?.accounts.find((a) => a.id === accounts.active);
  const myskin: { by: "uuid" | null; id: string } = active ? { by: active.kind === "online" ? "uuid" : null, id: active.uuid } : { by: null, id: "" };
  const addable = friends.filter((f) => !d.members.some((m) => m.public_key === f.friend.public_key));
  const [toAdd, setToAdd] = useState("");
  const [adding, setAdding] = useState(false);
  const add = async () => {
    const pk = toAdd || addable[0]?.friend.public_key;
    if (!pk) return;
    setAdding(true);
    try { await services.hearthAddMember(id, pk); setToAdd(""); }
    catch (e) { onError(errText(e)); }
    finally { setAdding(false); }
  };
  return (
    <>
      {d.blocker && (
        <div className="hearth-banner" role="status">
          <Icon d={ICONS.alert} size={20} />
          <span className="hearth-row-txt">
            <strong>{d.blocker.member.name} avait la version la plus récente et n'est pas revenu depuis {plural(d.blocker.days, "jour", "jours")}.</strong>
            <span className="hearth-meta">Le groupe peut continuer sans lui avec la version qu'il a : la majorité doit être d'accord.</span>
          </span>
          <Button variant="secondary" onClick={() => { services.hearthContinueWithout(id, d.blocker!.member.public_key).catch((e: unknown) => onError(errText(e))); }}>
            Continuer sans {d.blocker.member.name}
          </Button>
        </div>
      )}
      <Proposals d={d} services={services} onError={onError} />
      <section aria-label="Membres" className="hearth-block">
        <h2 className="hearth-sr">{plural(d.members.length, "membre", "membres")}</h2>
        <ul className="hearth-rows">
          {d.members.map((m) => (
            <li key={m.public_key} className="hearth-row">
              <Avatar name={m.name} size={36} presence={m.online ? "online" : "offline"} services={services} skin={m.is_me ? myskin : undefined} />
              <span className="hearth-row-txt">
                <strong>{m.name}{m.is_me ? " (toi)" : ""}{m.is_creator ? " · créateur" : ""}</strong>
                <span className="hearth-meta">
                  {m.online ? "En ligne" : m.unseen_days != null ? `Pas vu depuis ${plural(m.unseen_days, "jour", "jours")}` : "Hors ligne"}
                  {" · "}{SYNC_LABEL[m.sync]}{m.version != null ? ` (version ${m.version})` : ""}
                </span>
              </span>
              {!m.is_me && (
                <Button
                  variant="danger-quiet" aria-label={`Retirer ${m.name}`}
                  onClick={() => ask({
                    title: `Retirer ${m.name} ?`, action: "Retirer", danger: true,
                    text: `${m.name} ne pourra plus rejoindre ce serveur. Selon les règles du groupe, le retrait peut demander l'accord de la majorité.`,
                    run: () => services.hearthRemoveMember(id, m.public_key),
                  })}
                >Retirer</Button>
              )}
              {m.is_me && <Button variant="danger-quiet" onClick={leave}>Quitter</Button>}
            </li>
          ))}
        </ul>
        {addable.length > 0 && (
          <div className="hearth-add">
            <div className="cl-field">
              <Select aria-label="Ami à ajouter" value={toAdd || addable[0]!.friend.public_key} onChange={setToAdd}
                options={addable.map((f) => ({ value: f.friend.public_key, label: f.friend.name }))} />
            </div>
            <Button variant="secondary" loading={adding} icon={<Icon d={ICONS.userPlus} />} onClick={() => { void add(); }}>Ajouter au groupe</Button>
          </div>
        )}
      </section>
    </>
  );
}
