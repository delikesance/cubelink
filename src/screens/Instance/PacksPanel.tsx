import { useCallback, useEffect, useState } from "react";
import type { PackEntry, PackKind, Services } from "../../services";
import { Button } from "../../ui";
import { Panel } from "../Main/Panel";
import { formatSize } from "../Main/modsFormat";

export interface PacksPanelProps {
  services: Services;
  instanceId: string;
  /** Ouvre « Parcourir » sur ce type de contenu pour cette instance. */
  onBrowse: (kind: PackKind | "mod") => void;
}

// Retire le préfixe technique du backend (« introuvable : », « entrée invalide : »…).
const errMsg = (e: unknown) => (e instanceof Error ? e.message : String(e)).replace(/^[a-zéèêàçùîô' -]{3,24}\s:\s+/, "");
const baseName = (p: string) => p.split(/[\\/]/).pop() ?? p;
const isZip = (p: string) => /\.zip$/i.test(p);
// Chargeurs de shaders ACTIFS (un .jar.disabled ne charge rien) : Iris, Oculus ou OptiFine.
const hasShaderLoader = (mods: { file: string; enabled: boolean }[]) => mods.some((m) => m.enabled && /iris|oculus|optifine/i.test(m.file));

const SECTIONS: Record<PackKind, { title: string; empty: string; list: string }> = {
  resourcepack: { title: "Packs de ressources", empty: "Aucun pack de ressources.", list: "Packs de ressources installés" },
  shader: { title: "Shaders", empty: "Aucun shader.", list: "Shaders installés" },
};

function PackSection({ services, instanceId, kind, onBrowse, children }: {
  services: Services; instanceId: string; kind: PackKind; onBrowse: () => void; children?: React.ReactNode;
}) {
  const [packs, setPacks] = useState<PackEntry[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Un dossier (pack décompressé, parfois modifié à la main) se retire en deux clics ; un retrait à la fois.
  const [confirming, setConfirming] = useState<string | null>(null);
  const [removing, setRemoving] = useState<string | null>(null);
  const { title, empty, list } = SECTIONS[kind];

  useEffect(() => {
    let alive = true;
    setPacks(null);
    services.packsList(instanceId, kind).then(
      (l) => { if (alive) setPacks(l); },
      (e: unknown) => { if (alive) { setPacks([]); setError(errMsg(e)); } },
    );
    return () => { alive = false; };
  }, [services, instanceId, kind]);

  const pick = async () => {
    setError(null);
    try {
      const paths = await services.pickFiles({ extensions: ["zip"], multiple: true });
      const added: PackEntry[] = [];
      const failed: string[] = [];
      for (const p of paths.filter(isZip)) {
        try { added.push(await services.packsAdd(instanceId, kind, p)); }
        catch (e) { failed.push(`${baseName(p)} (${errMsg(e)})`); }
      }
      if (added.length) setPacks((cur) => [...(cur ?? []), ...added]);
      if (failed.length) setError(`Échec de l'ajout : ${failed.join(", ")}.`);
    } catch (e) { setError(errMsg(e)); }
  };

  const remove = async (p: PackEntry) => {
    setError(null);
    if (p.is_dir && confirming !== p.file) { setConfirming(p.file); return; }
    setConfirming(null);
    setRemoving(p.file);
    try {
      await services.packsRemove(instanceId, kind, p.file);
      setPacks((cur) => (cur ?? []).filter((x) => x.file !== p.file));
    } catch (e) { setError(errMsg(e)); }
    finally { setRemoving(null); }
  };

  return (
    <section className="ipg-packs-sec" aria-label={title}>
      <div className="ipg-packs-head">
        <h2 className="ipg-packs-h">{title}</h2>
        <div className="dr-search-actions">
          <Button onClick={onBrowse}>Parcourir</Button>
          <Button variant="secondary" onClick={() => { void pick(); }}>Ajouter un .zip</Button>
        </div>
      </div>
      {children}
      {error && <p className="home-err" role="alert">{error}</p>}
      {packs === null ? <p className="dr-count" role="status">Chargement…</p>
        : packs.length === 0 ? <p className="dr-empty">{empty}</p>
        : (
          <ul className="dr-list" aria-label={list}>
            {packs.map((p) => (
              <li key={p.file} className="dr-row">
                <span className="dr-nm">
                  <span className="n">{p.file}</span>
                  <span className="m">
                    <span>{p.is_dir ? "Dossier" : formatSize(p.size)}</span>
                    {p.custom && <span className="dr-chip">Personnalisé</span>}
                  </span>
                </span>
                <Button
                  variant="secondary" disabled={removing !== null}
                  aria-label={confirming === p.file ? `Confirmer le retrait du dossier ${p.file}` : `Retirer ${p.file}`}
                  onClick={() => { void remove(p); }}
                >{confirming === p.file ? "Confirmer le retrait" : "Retirer"}</Button>
              </li>
            ))}
          </ul>
        )}
    </section>
  );
}

/** Onglet « Packs & shaders » : packs de ressources et shaders de l'instance (liste, retrait, ajout d'un .zip, catalogue). */
export function PacksPanel({ services, instanceId, onBrowse }: PacksPanelProps) {
  const [needsIris, setNeedsIris] = useState(false);
  const checkIris = useCallback(() => {
    services.modsList(instanceId).then((m) => setNeedsIris(!hasShaderLoader(m)), () => setNeedsIris(false));
  }, [services, instanceId]);
  useEffect(checkIris, [checkIris]);

  return (
    <Panel>
      <div className="dr-body ipg-packs">
        <PackSection services={services} instanceId={instanceId} kind="resourcepack" onBrowse={() => onBrowse("resourcepack")} />
        <PackSection services={services} instanceId={instanceId} kind="shader" onBrowse={() => onBrowse("shader")}>
          {needsIris && (
            <p className="ipg-packs-note" role="note">
              Les shaders demandent Iris (ou Oculus), installé et activé.{" "}
              <Button variant="secondary" onClick={() => onBrowse("mod")}>Trouver Iris</Button>
            </p>
          )}
        </PackSection>
        <p className="ipg-meta">Active-les en jeu : Options → Packs de ressources / Shaders.</p>
      </div>
    </Panel>
  );
}
