// Propositions de vote en cours sur un serveur de groupe.
import type { HearthDetail, HearthProposal, Services } from "../../services/types";
import { Badge, Button } from "../../ui";
import { errText } from "./format";

const PROPOSAL_LABEL = (p: HearthProposal): string => {
  const who = p.subject?.name ?? "un membre";
  switch (p.kind) {
    case "continue_without": return `Continuer sans ${who}`;
    case "add_member": return `Ajouter ${who} au groupe`;
    case "remove_member": return `Retirer ${who} du groupe`;
    case "pack_update": return "Mettre à jour le modpack du groupe";
    case "set_governance": return "Passer les décisions à la majorité";
    case "leave": return `${who} quitte le groupe`;
  }
};

export function Proposals({ d, services, onError }: { d: HearthDetail; services: Services; onError: (m: string) => void }) {
  if (d.proposals.length === 0) return null;
  return (
    <section aria-label="Décisions du groupe" className="hearth-block">
      <h2>Décisions en attente</h2>
      <ul className="hearth-rows">
        {d.proposals.map((p) => (
          <li key={p.id} className="hearth-row">
            <span className="hearth-row-txt"><strong>{PROPOSAL_LABEL(p)}</strong><span className="hearth-meta">{p.approvals} sur {p.needed} accords nécessaires</span></span>
            {p.i_voted ? <Badge tone="ok">Tu as voté</Badge> : (
              <Button variant="secondary" disabled={!p.can_vote} onClick={() => { services.hearthVote(d.card.id, p.id).catch((e: unknown) => onError(errText(e))); }}>Approuver</Button>
            )}
          </li>
        ))}
      </ul>
    </section>
  );
}
