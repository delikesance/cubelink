// Pastille « problème de compatibilité » d'une ligne de mod.
import type { ModIssue } from "../../services";
import { ICONS, Icon } from "../../ui";

export const issueWord = (n: number) => `${n} problème${n > 1 ? "s" : ""} de compatibilité`;

/** Pastille d'alerte d'une ligne : message en title et en texte masqué. */
export function IssueBadge({ issues }: { issues: ModIssue[] }) {
  const danger = issues.some((i) => i.severity === "error");
  const text = issues.map((i) => i.message).join(" ");
  return (
    <span className={`dr-flag ${danger ? "is-error" : "is-warn"}`} title={text}>
      <Icon d={ICONS.alert} size={14} />
      <span className="home-sr">{text}</span>
    </span>
  );
}
