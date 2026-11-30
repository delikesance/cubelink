// Menu « Version du modpack » : changer de version à la volée (plus récente ou plus ancienne, pré-versions comprises).
// Le changement passe par la mise à jour de modpack (fichiers du joueur gardés, annulable) : voir PackUpdate.
import { useEffect, useState } from "react";
import type { ModpackVersion, Services } from "../../services";
import { Button, Select } from "../../ui";

const CHANNELS: Record<string, string> = { beta: "bêta", alpha: "alpha" };

/** « 1.5.0-beta · bêta », « 1.4.2 · installée ». */
export function versionLabel(v: ModpackVersion): string {
  const tags = [CHANNELS[v.channel], v.installed && "installée"].filter(Boolean);
  return [v.version_number || v.name, ...tags].join(" · ");
}

/**
 * Versions du modpack de l'instance, rechargées quand l'instance, la version installée ou `refresh` changent.
 * Hors ligne : liste vide (nouvel essai au prochain `refresh`).
 */
export function usePackVersions(services: Pick<Services, "modpackVersions">, instanceId: string, installedId: string, enabled: boolean, refresh: number): ModpackVersion[] {
  const [list, setList] = useState<ModpackVersion[]>([]);
  useEffect(() => {
    setList([]);
    if (!enabled) return;
    let on = true;
    services.modpackVersions(instanceId).then((l) => { if (on) setList(l); }, () => {});
    return () => { on = false; };
  }, [services, instanceId, installedId, enabled, refresh]);
  return list;
}

/** Sens du changement : `null` si la version installée n'est plus dans la liste (date inconnue). */
export type Direction = "newer" | "older" | null;

type PickerProps = {
  versions: ModpackVersion[];
  locked: boolean;
  onPick: (v: ModpackVersion, direction: Direction) => void;
};

function directionOf(target: ModpackVersion, installed: ModpackVersion | undefined): Direction {
  if (!installed) return null;
  return target.published < installed.published ? "older" : "newer";
}

const BUTTON: Record<string, string> = { newer: "Passer à cette version", older: "Revenir à cette version", unknown: "Choisir cette version" };

export function PackVersionPicker({ versions, locked, onPick }: PickerProps) {
  const installed = versions.find((v) => v.installed);
  const [picked, setPicked] = useState("");
  // Nouvelle version installée (changement fait, liste rechargée) : le menu revient dessus.
  useEffect(() => { setPicked(""); }, [installed?.version_id]);
  if (versions.length < 2) return null;
  // Sans choix du joueur (ou choix disparu de la liste) : la version installée, sinon la plus récente.
  const chosen = versions.some((v) => v.version_id === picked) ? picked : (installed ?? versions[0]!).version_id;
  const target = versions.find((v) => v.version_id === chosen);
  const direction = target ? directionOf(target, installed) : null;
  const label = !target || target.installed ? "Version installée" : BUTTON[direction ?? "unknown"];
  return (
    <div className="ipg-upd-act">
      <label className="ipg-note" htmlFor="pack-version">Version du modpack</label>
      <Select id="pack-version" value={chosen} onChange={setPicked} options={versions.map((v) => ({ value: v.version_id, label: versionLabel(v) }))} />
      <Button variant="secondary" disabled={locked || !target || target.installed} onClick={() => { if (target) onPick(target, direction); }}>{label}</Button>
      {locked && target && !target.installed && <span className="ipg-note">Ferme le jeu pour changer de version.</span>}
    </div>
  );
}
