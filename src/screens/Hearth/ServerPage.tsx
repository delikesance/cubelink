import { useEffect, useRef, useState } from "react";
import "./hearth.css";
import { useShell } from "../../app/context";
import { useHearthDetail } from "../../app/useHearth";

import { HearthLeaveError } from "../../services/types";
import type { FriendWithPresence, Instance } from "../../services/types";
import { BackButton, Button, Card, Icon, ICONS, StatusDot } from "../../ui";

import { crashText, voiceText, errText, exportText, fmtDate, fmtPlayed, fmtSize, mainAction, plural, resumeLabel, stateHint, stateText } from "./format";
import { useHearthRun } from "./usePlay";
import { PackInstall } from "./PackInstall";
import { Settings } from "./ServerSettings";
import { History } from "./History";
import { Members } from "./Members";
import { ConfirmDialog } from "./ConfirmDialog";
import type { Confirm } from "./ConfirmDialog";

const TABS = [["membres", "Membres"], ["historique", "Historique"], ["reglages", "Réglages"]] as const;
type Tab = (typeof TABS)[number][0];

/** Page d'un serveur de groupe : état et action principale en haut, puis Membres, Historique et Réglages. */
export default function ServerPage({ id }: { id: string }) {
  const { services, navigate, params } = useShell();
  const { detail, error: loadError, reload } = useHearthDetail(services, id);
  // Panneau « Installer le modpack » : ouvert par le bouton ou par install=1, gardé ouvert une fois le transfert lancé.
  const [installOpen, setInstallOpen] = useState(params.install === "1");
  const [packActive, setPackActive] = useState(false);
  const [tab, setTab] = useState<Tab>("membres");
  const [instances, setInstances] = useState<Instance[]>([]);
  const [friends, setFriends] = useState<FriendWithPresence[]>([]);
  const [confirm, setConfirm] = useState<Confirm | null>(null);
  const [error, setError] = useState<string | null>(null);
  const { run, error: runError, busy, eula } = useHearthRun(services);
  const title = useRef<HTMLHeadingElement>(null);

  useEffect(() => {
    let alive = true;
    services.instancesList().then((l) => { if (alive) setInstances(l); }, () => {});
    services.friendList().then((l) => { if (alive) setFriends(l); }, () => {});
    return () => { alive = false; };
  }, [services]);
  useEffect(() => { if (detail) title.current?.focus({ preventScroll: true }); }, [detail?.card.id]);

  if (loadError) {
    return (
      <div className="hearth-page">
        <h1 ref={title} tabIndex={-1}>Serveur introuvable</h1>
        <p role="alert" className="hearth-err">{loadError}</p>
        <Button variant="secondary" onClick={() => navigate("main")}>Retour à l'accueil</Button>
      </div>
    );
  }
  if (!detail) return <div className="hearth-page"><p role="status">Chargement du serveur…</p></div>;

  const c = detail.card;
  const act = mainAction(c);
  const hint = stateHint(c, detail.members.filter((m) => !m.is_me && !m.online).map((m) => m.name));
  const wrap = (x: Confirm): Confirm => ({ ...x, run: async () => { const next = await x.run(); if (!next) reload(); return next; } });
  const ask = (x: Confirm) => setConfirm(wrap(x));
  // Suppression locale : seul choix explicite de l'utilisateur, jamais un repli automatique (#57). Rien n'est annoncé au groupe.
  const deleteWorld = (title: string, text: string, action: string): Confirm => wrap({
    title, text, action, danger: true, exportFirst: true,
    run: async () => { await services.hearthForget(c.id); navigate("main"); },
  });
  const lastMember = () => deleteWorld(
    `Tu es le dernier membre de « ${c.name} »`,
    "Personne d'autre n'a une copie du monde : quitter est impossible, et le supprimer efface la seule copie, sans retour possible.",
    "Supprimer le monde",
  );
  const unreachable = () => deleteWorld(
    "Personne n'est joignable",
    "Aucun ami du groupe n'est connecté : ton départ ne leur sera pas annoncé, et ils te compteront encore dans le groupe. "
      + (detail.settings.outbox_pending > 0 ? `${plural(detail.settings.outbox_pending, "partie n'a pas été envoyée et sera perdue", "parties n'ont pas été envoyées et seront perdues")}. ` : "")
      + "Supprimer quand même le monde de ce PC ? Tu pourras être réinvité plus tard.",
    "Supprimer quand même",
  );
  // Ma dernière partie n'a été remise à personne : quitter maintenant la perd pour le groupe (#56). Le serveur est déjà arrêté.
  const notSent = (): Confirm => wrap({
    title: "Ta dernière partie n'est pas encore partie",
    text: "Aucun ami ne l'a reçue : si tu quittes maintenant, elle sera perdue pour le groupe. Tu peux attendre qu'un ami soit connecté et réessayer.",
    action: "Quitter quand même", danger: true, exportFirst: true,
    busyText: "Quitter le groupe…",
    run: () => leaveNow(true),
  });
  // Une fin de partie non publiée, gardée de côté, part avec le monde : on le dit avant (#61). Le serveur est déjà arrêté.
  const unpublished = (): Confirm => wrap({
    title: "Une partie n'a pas été publiée",
    text: "Tu as une fin de partie gardée de côté sur ce PC, que personne d'autre n'a reçue. Si tu quittes maintenant, elle est supprimée avec le monde. Tu peux d'abord la publier ou la supprimer depuis cette page.",
    action: "Quitter quand même", danger: true, exportFirst: true,
    busyText: "Quitter le groupe…",
    run: () => leaveNow(true),
  });
  const leaveNow = async (force: boolean): Promise<void | Confirm> => {
    try { await services.hearthLeave(c.id, force); } catch (e) {
      // Seuls ces codes mènent à autre chose qu'une erreur affichée, et la suppression n'arrive qu'après une nouvelle
      // confirmation. Toute autre erreur est relancée : la boîte l'affiche et le monde reste en place.
      if (e instanceof HearthLeaveError && e.code === "last_member") return lastMember();
      if (e instanceof HearthLeaveError && e.code === "unreachable") return unreachable();
      if (e instanceof HearthLeaveError && e.code === "outbox_pending" && !force) return notSent();
      if (e instanceof HearthLeaveError && e.code === "orphan_pending" && !force) return unpublished();
      throw e;
    }
    navigate("main");
  };
  const leave = () => {
    // Seul dans le groupe : le texte « le serveur continue pour les autres » serait faux, et Quitter serait refusé.
    if (detail.members.length <= 1) { setConfirm(lastMember()); return; }
    ask({
      title: `Quitter « ${c.name} » ?`, action: "Quitter", danger: true, exportFirst: true,
      text: "Le monde copié sur ce PC est supprimé. Le serveur continue pour les autres membres, même si c'est toi qui l'as créé. Tu pourras être réinvité plus tard.",
      busyText: "Envoi de ta dernière partie aux autres membres avant de quitter… Ça peut prendre quelques minutes.",
      run: () => leaveNow(false),
    });
  };
  const shownError = error ?? runError;
  // Exporter : écrit un monde solo dans l'instance du groupe et rend la phrase à afficher (la page n'est pas rechargée : rien ne change dans le groupe).
  const exportWorld = async (versionId?: string): Promise<string> => exportText(await services.hearthExportSolo(c.id, versionId), detail.settings.instance_name);
  const canExport = !!c.instance_id && detail.versions.some((v) => v.available);
  const exporter = canExport ? () => exportWorld() : undefined;
  const playFrom = (versionId: string) => { void run(() => services.hearthPlayFromVersion(c.id, versionId), c.id); };

  return (
    <div className="hearth-page">
      <header className="hearth-page-head">
        <BackButton label="Accueil" onClick={() => navigate("main")} />
        <div className="hearth-hero">
          <div className="hearth-hero-id">
            <h1 ref={title} tabIndex={-1}>{c.name}</h1>
            <p className="hearth-meta">{c.minecraft} · {c.loader}</p>
            <StatusDot tone={c.state === "hosting" ? "ok" : c.state === "idle" ? "neutral" : c.state === "hosted" ? "accent" : "warn"} label={stateText(c)} />
          </div>
          <div className="hearth-hero-cta">
            {act.kind === "play" && <Button size="lg" loading={busy} icon={<Icon d={ICONS.play} fill />} onClick={() => { void run(() => services.hearthPlay(c.id), c.id); }}>{act.label}</Button>}
            {act.kind === "stop" && <Button variant="secondary" loading={busy} onClick={() => { void run(() => services.hearthStop(c.id)); }}>{act.label}</Button>}
          </div>
          {hint && <p className="hearth-hint">{hint}</p>}
        </div>
        {shownError && <p className="hearth-err" role="alert">{shownError}</p>}
      </header>

      {c.state === "unclean" && c.unclean && (
        <div className="hearth-banner" role="status">
          <Icon d={ICONS.alert} size={20} />
          <span className="hearth-row-txt">
            <strong>La partie de {c.unclean.holder.name} s'est mal terminée.</strong>
            <span className="hearth-meta">{c.unclean.checkpoint_at != null ? `Dernier point de reprise : ${fmtDate(c.unclean.checkpoint_at)}.` : "Aucun point de reprise connu."}</span>
          </span>
          <Button loading={busy} onClick={() => { const r = resumeLabel(c); void run(() => services.hearthUncleanChoice(c.id, r.choice), c.id); }}>{resumeLabel(c).label}</Button>
          <Button variant="secondary" onClick={() => { void run(() => services.hearthUncleanChoice(c.id, "wait")); }}>Attendre</Button>
        </div>
      )}

      {c.crash && (
        <div className="hearth-banner" role="status">
          <Icon d={ICONS.alert} size={20} />
          <span className="hearth-row-txt">
            <strong>{crashText(c)}</strong>
            <span className="hearth-meta">
              {c.crash.mine
                ? "Le monde de cette partie n'a pas été publié : il est gardé de côté sur ce PC, à toi de choisir ce que tu en fais."
                : "Son monde n'a pas été publié : le groupe repart du dernier point de reprise."}
            </span>
          </span>
        </div>
      )}

      {voiceText(c) && (
        <div className="hearth-banner" role="status">
          <Icon d={ICONS.alert} size={20} />
          <span className="hearth-row-txt">
            <strong>Chat vocal non pris en charge</strong>
            <span className="hearth-meta">Le serveur du groupe ne passe que par le tunnel de Cubelink, qui ne transporte pas la voix. Le mod reste chez toi mais ne sera pas chargé sur le serveur : jouez sans voix, ou utilisez une application de discussion à part.</span>
          </span>
        </div>
      )}

      {detail.orphans.length > 0 && (
        <section className="hearth-block hearth-fork hearth-orphans" aria-label="Fin de partie non publiée">
          <h2>Une fin de partie n'a pas été publiée</h2>
          <p className="hearth-meta">
            Une de tes parties ne s'est pas terminée proprement (plantage, arrêt du PC ou fermeture trop longue). Elle est gardée de côté sur ce PC : personne d'autre ne l'a reçue, et rien n'est publié sans ton accord.
            Si le groupe a joué depuis, la publier crée deux versions du monde et tu choisiras laquelle garder.
          </p>
          <ul className="hearth-rows">
            {detail.orphans.map((o) => (
              <li key={o.id} className="hearth-row">
                <span className="hearth-row-txt">
                  <strong>Partie du {fmtDate(o.at)}</strong>
                  <span className="hearth-meta">
                    {o.played_secs > 0 ? `${fmtPlayed(o.played_secs)} de jeu · ` : ""}{fmtSize(o.size_bytes)}
                    {o.base_number != null ? ` · partie de la version ${o.base_number}` : ""}
                  </span>
                </span>
                <Button aria-label={`Publier la fin de partie du ${fmtDate(o.at)}`} onClick={() => { services.hearthOrphanPublish(c.id, o.id).then(reload, (e: unknown) => setError(errText(e))); }}>Publier la fin de partie</Button>
                <Button
                  variant="secondary"
                  aria-label={`Supprimer la fin de partie du ${fmtDate(o.at)}`}
                  onClick={() => ask({
                    title: "Supprimer cette fin de partie ?", action: "Supprimer", danger: true,
                    text: "Ces minutes de jeu ne sont plus nulle part ailleurs : une fois supprimées, il n'y a pas de retour possible.",
                    run: () => services.hearthOrphanDiscard(c.id, o.id),
                  })}
                >Supprimer</Button>
              </li>
            ))}
          </ul>
          <p className="hearth-meta">« La mettre de côté » ne demande rien : laisse-la là, elle reste gardée tant que tu ne choisis pas.</p>
        </section>
      )}

      {c.state === "pack_missing" && (
        <div className="hearth-banner" role="status">
          <Icon d={ICONS.alert} size={20} />
          <span className="hearth-row-txt">
            <strong>Le modpack du groupe n'est pas installé sur ce PC.</strong>
            <span className="hearth-meta">Installe-le depuis un membre en ligne, ou choisis une de tes instances qui contient exactement le même modpack.</span>
          </span>
          <Button onClick={() => setInstallOpen(true)}>Installer le modpack</Button>
          {instances.filter((i) => i.minecraft === c.minecraft && i.loader.loader === c.loader.toLowerCase()).map((i) => (
            <Button key={i.id} variant="secondary" onClick={() => { services.hearthSetInstance(c.id, i.id).then(reload, (e: unknown) => setError(errText(e))); }}>Utiliser {i.name}</Button>
          ))}
        </div>
      )}

      {installOpen && (c.state === "pack_missing" || packActive) && (
        <PackInstall groupId={c.id} services={services} onStarted={() => setPackActive(true)} onDone={reload} />
      )}

      {(c.state === "fork" || detail.fork.length > 0) && (
        <section className="hearth-block hearth-fork" aria-label="Deux versions du monde">
          <h2>Deux versions du monde existent</h2>
          <p className="hearth-meta">Deux membres ont joué en même temps. Choisis la version à garder : l'autre reste dans l'historique et peut être restaurée.</p>
          <ul className="hearth-rows">
            {detail.fork.map((b) => (
              <li key={b.version_id} className="hearth-row">
                <span className="hearth-row-txt">
                  <strong>Version de {b.author_name}</strong>
                  <span className="hearth-meta">Version {b.number} · {fmtDate(b.created_at)} · {fmtPlayed(b.played_secs)} de jeu · {fmtSize(b.total_size)}</span>
                </span>
                <Button aria-label={`Garder la version de ${b.author_name}`} onClick={() => { services.hearthResolveFork(c.id, b.version_id).then(reload, (e: unknown) => setError(errText(e))); }}>Garder celle-ci</Button>
              </li>
            ))}
          </ul>
        </section>
      )}

      <Card className="hearth-tabs-card">
        <div className="hearth-tabs" role="tablist" aria-label="Sections du serveur">
          {TABS.map(([k, label]) => (
            <button key={k} type="button" role="tab" id={`hearth-tab-${k}`} aria-selected={tab === k} aria-controls="hearth-panel" onClick={() => setTab(k)}>{label}</button>
          ))}
        </div>
        <div id="hearth-panel" role="tabpanel" aria-labelledby={`hearth-tab-${tab}`} className="hearth-panel">
          {tab === "membres" && <Members d={detail} services={services} friends={friends} ask={ask} onError={setError} leave={leave} />}
          {tab === "historique" && <History d={detail} services={services} ask={ask} exportWorld={exportWorld} playFrom={playFrom} />}
          {tab === "reglages" && <Settings d={detail} services={services} instances={instances} ask={ask} onError={setError} exportWorld={exportWorld} />}
        </div>
      </Card>
      {confirm && <ConfirmDialog c={confirm} onClose={(next) => setConfirm(next ?? null)} exporter={exporter} />}
      {eula}
    </div>
  );
}
