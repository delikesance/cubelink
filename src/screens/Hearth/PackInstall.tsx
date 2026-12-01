import { useCallback, useEffect, useRef, useState } from "react";
import type { HearthPackPlan, Services } from "../../services/types";
import { Button, ProgressBar } from "../../ui";
import { formatBytes, percent } from "../Install/format";
import { useTransfer } from "../Install/useTransfer";
import { errText } from "./format";

type PlanState =
  | { kind: "loading" }
  | { kind: "linked"; name: string }
  | { kind: "ready"; pack: HearthPackPlan }
  | { kind: "error"; message: string };

const files = (n: number) => `${n} fichier${n > 1 ? "s" : ""}`;

function Listing({ title, items, note, testId }: { title: string; items: string[]; note?: string; testId: string }) {
  if (items.length === 0) return null;
  return (
    <div data-testid={testId}>
      <h3>{title}</h3>
      <ul>{items.map((u) => <li key={u}>{u}</li>)}</ul>
      {note && <p>{note}</p>}
    </div>
  );
}

/** Récupère le modpack du groupe chez un membre en ligne : plan, accord pour les fichiers inconnus, transfert. */
export function PackInstall({ groupId, services, onDone, onStarted }: { groupId: string; services: Services; onDone: () => void; onStarted?: () => void }) {
  const [state, setState] = useState<PlanState>({ kind: "loading" });
  const [trusted, setTrusted] = useState(false);
  const [starting, setStarting] = useState(false);
  const [startError, setStartError] = useState<string | null>(null);
  const [transfer, setTransfer] = useState(false);
  const t = useTransfer(services);
  const doneCalled = useRef(false);
  const onDoneRef = useRef(onDone);
  onDoneRef.current = onDone;
  const onStartedRef = useRef(onStarted);
  onStartedRef.current = onStarted;

  const load = useCallback(() => {
    let alive = true;
    setState({ kind: "loading" });
    setTrusted(false);
    // D'abord une de mes instances qui a déjà ce modpack (liée sans transfert), sinon un membre en ligne.
    services.hearthPackLinkLocal(groupId)
      .then((name) => {
        if (!alive) return;
        if (name) { setState({ kind: "linked", name }); onStartedRef.current?.(); onDoneRef.current(); return; }
        return services.hearthPackPlan(groupId).then((pack) => { if (alive) setState({ kind: "ready", pack }); });
      })
      .catch((e: unknown) => { if (alive) setState({ kind: "error", message: errText(e) }); });
    return () => { alive = false; };
  }, [groupId, services]);
  useEffect(() => load(), [load]);

  useEffect(() => {
    if (transfer && t.phase === "done" && !doneCalled.current) {
      doneCalled.current = true;
      onDoneRef.current();
    }
  }, [transfer, t.phase]);

  if (state.kind === "loading") return <p role="status" className="hearth-meta">Recherche du modpack chez les membres en ligne…</p>;
  if (state.kind === "linked") return <p role="status" className="hearth-pack">Modpack trouvé sur ce PC : l'instance « {state.name} » est liée au serveur.</p>;
  if (state.kind === "error") {
    return (
      <div className="hearth-pack">
        <p role="alert" className="hearth-err">{state.message}</p>
        <div><Button variant="secondary" onClick={load}>Réessayer</Button></div>
      </div>
    );
  }

  const { from, plan } = state.pack;
  const unknown = plan.unknown_mods;
  const unchecked = plan.unknown_unchecked ?? [];
  const scripts = plan.unknown_scripts ?? [];
  const toAccept = unknown.length + unchecked.length + scripts.length;
  const canInstall = !starting && (toAccept === 0 || trusted);

  const install = async () => {
    setStarting(true);
    setStartError(null);
    t.reset();
    doneCalled.current = false;
    try {
      // Le transfert peut émettre ses événements avant que l'appel ne rende la main : la progression est déjà écoutée.
      await services.hearthPackInstall(groupId, from.public_key, plan.manifest_hash, trusted);
      setTransfer(true);
      onStarted?.();
    } catch (e) {
      const msg = errText(e);
      setStarting(false);
      if (/a changé/.test(msg)) load();
      setStartError(msg);
    }
  };

  if (transfer) {
    const failed = t.phase === "failed";
    return (
      <div className="hearth-pack">
        {t.phase === "done" ? (
          <p role="status">Modpack installé : le serveur est prêt.</p>
        ) : failed ? (
          <>
            <p role="alert" className="hearth-err">{t.p?.error ?? "Le transfert du modpack n'a pas abouti."}</p>
            <div><Button onClick={() => { setTransfer(false); setStarting(false); load(); }}>Réessayer</Button></div>
          </>
        ) : (
          <ProgressBar value={t.p ? percent(t.p) : null} label={`Réception du modpack de ${from.name}`} showValue />
        )}
      </div>
    );
  }

  return (
    <div className="hearth-pack">
      <strong>Modpack de {from.name}</strong>
      <p className="hearth-meta">
        {files(plan.to_receive)} à recevoir ({formatBytes(plan.to_receive_bytes)}), {plan.cached} déjà sur ce PC
      </p>
      {toAccept > 0 && (
        <div className="hearth-pack-warn" role="note">
          <Listing testId="pack-unknown" title={unknown.length > 1 ? `${unknown.length} mods inconnus vont s'exécuter sur ton ordinateur` : "Un mod inconnu va s'exécuter sur ton ordinateur"} items={unknown} note="Ces mods ne sont pas référencés dans les catalogues : Cubelink ne peut pas les comparer à une version connue." />
          <Listing testId="pack-unchecked" title={unchecked.length > 1 ? `${unchecked.length} mods n'ont pas pu être vérifiés` : "Un mod n'a pas pu être vérifié"} items={unchecked} note="Cubelink n'a pas pu comparer ces jars aux catalogues : ils sont traités comme inconnus." />
          <Listing testId="pack-scripts" title={scripts.length > 1 ? `${scripts.length} scripts KubeJS vont s'exécuter dans le jeu` : "Un script KubeJS va s'exécuter dans le jeu"} items={scripts} />
          <p>Ces fichiers s'exécuteront avec les mêmes droits que le jeu. L'intégrité est vérifiée, pas la sécurité : vérifie-les avant d'accepter.</p>
          <label className="hearth-pack-trust">
            <input type="checkbox" checked={trusted} onChange={(e) => setTrusted(e.target.checked)} />
            <span>Je fais confiance à {from.name} pour {toAccept > 1 ? "ces fichiers" : "ce fichier"}</span>
          </label>
        </div>
      )}
      {(plan.warnings ?? []).map((w) =>
        w.kind === "disk" ? (
          <p key="disk" role="status" data-testid="pack-warn-disk">Il risque de manquer de place : il te faut {formatBytes(w.need)} libres, il en reste {formatBytes(w.free)}.</p>
        ) : (
          <p key="offline" role="status" data-testid="pack-warn-offline">Tu joues avec un compte hors ligne : le monde du groupe peut te refuser (« Failed to verify username »). Avec un compte Microsoft, la connexion passe.</p>
        ),
      )}
      {startError && <p role="alert" className="hearth-err">{startError}</p>}
      <div>
        <Button disabled={!canInstall} loading={starting} onClick={() => { void install(); }}>Installer</Button>
        {toAccept > 0 && !trusted && <span className="hearth-meta" aria-live="polite"> Coche la case de confiance pour activer « Installer ».</span>}
      </div>
    </div>
  );
}
