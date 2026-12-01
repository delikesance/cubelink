import { useCallback, useEffect, useId, useRef, useState, type CSSProperties, type KeyboardEvent } from "react";
import "./settings.css";
import { useScreenTitle, useServices, useShell } from "../../app/context";
import { useBack } from "../../app/context";
import { Button, Card, Field, Input } from "../../ui";
import { AboutPanel } from "./AboutPanel";
import { messageOf } from "./messageOf";
import { useCacheClear } from "./useCacheClear";

import { formatBytes } from "../Install/format";
import { IdentityBackup } from "./IdentityBackup";
import { Accounts } from "./Accounts";
import { useStageSupported } from "../../app/stage";
import { usePendingFriendLink } from "../../app/friendLink";

import { Icon } from "../../ui";
import "../Friends/friends.css";
import MyCode from "../Friends/MyCode";
import Requests from "../Friends/Requests";
import FriendsList from "../Friends/FriendsList";
import Add from "../Friends/Add";
import { NetResult } from "./netVerdict";
import { RAM_MANUAL_START_MB, RAM_WARN_SHARE } from "./settingsRules";
import { SECTION_ICONS } from "./sections";
import { netVerdict } from "./netVerdict";
import type { NetVerdict } from "./netVerdict";
import { RAM_MIN_MB, RAM_MAX_MB, RAM_AUTO_MB, gbLabel, validateRam, DEFAULT_HOTKEY, validateHotkey, validateJavaPath } from "./settingsRules";
import type { SettingsData } from "./settingsRules";
import { SECTIONS } from "./sections";
import type { SectionId } from "./sections";

export interface SettingsProps {
  /** Test de connexion réel (à brancher) ; renvoie une phrase de résultat. */
  testConnection?: () => Promise<string>;
}

export default function Settings({ testConnection }: SettingsProps = {}) {
  useScreenTitle(null);
  const services = useServices();
  const { params } = useShell();
  const uid = useId();
  const alive = useRef(true);
  const cancelClearRef = useRef<HTMLButtonElement>(null);
  const back = useBack("main");
  const backRef = useRef(back);
  backRef.current = back;
  const h1 = useRef<HTMLHeadingElement>(null);
  useEffect(() => { h1.current?.focus(); }, []);
  const tabRefs = useRef<Record<string, HTMLButtonElement | null>>({});

  const initial = SECTIONS.find((s) => s.id === params.tab)?.id ?? "compte";
  const [section, setSection] = useState<SectionId>(initial);
  const [settings, setSettings] = useState<SettingsData | null>(null);
  const [saved, setSaved] = useState("");
  const [friendsRev, setFriendsRev] = useState(0);
  // Lien ami ouvert depuis le système : on passe sur l'onglet Amis, où « Ajouter un ami » le reprend.
  const incomingLink = usePendingFriendLink();
  useEffect(() => { if (incomingLink) setSection("amis"); }, [incomingLink]);
  const [error, setError] = useState<string | null>(null);
  const [netMsg, setNetMsg] = useState("");
  const [javaPath, setJavaPath] = useState("");
  const [ram, setRam] = useState("");
  // RAM physique du PC en Mo (`null` : illisible ou pas encore lue).
  const [sysRam, setSysRam] = useState<number | null>(null);
  const [hotkey, setHotkey] = useState(DEFAULT_HOTKEY);
  // Interrupteur de sécurité des serveurs de groupe : `null` tant qu'il n'est pas lu.
  const [hearthOn, setHearthOn] = useState<boolean | null>(null);
  // Le jeu intégré n'existe que sous Windows et Linux (X11) : ailleurs le réglage n'aurait aucun effet, il n'est pas montré.
  const stageSupported = useStageSupported(services);
  // Sans jeu intégré il n'y a pas de panneau « en jeu » : son raccourci ne sert à rien, on le dit plutôt que de le laisser modifiable.
  const embeddedOff = stageSupported && settings?.embedded_game === false;

  useEffect(() => {
    alive.current = true;
    services.settingsGet().then(
      (s) => {
        if (!alive.current) return;
        setSettings(s);
        setJavaPath(s.java_path ?? "");
        setRam(String(s.default_ram_mb === RAM_AUTO_MB ? RAM_MANUAL_START_MB : s.default_ram_mb));
        setHotkey(s.overlay_hotkey || DEFAULT_HOTKEY);
      },
      (e) => { if (alive.current) setError(messageOf(e)); },
    );
    services.systemRamMb().then((mb) => { if (alive.current) setSysRam(mb); }, () => {});
    services.hearthEnabled().then((v) => { if (alive.current) setHearthOn(v); }, () => { if (alive.current) setHearthOn(false); });
    return () => { alive.current = false; };
  }, [services]);

  const toggleHearth = useCallback(async (on: boolean) => {
    setSaved("");
    setError(null);
    try {
      await services.hearthSetEnabled(on);
      if (!alive.current) return;
      setHearthOn(on);
      setSaved("Enregistré");
    } catch (e) {
      if (alive.current) setError(messageOf(e));
    }
  }, [services]);

  const update = useCallback(async (patch: Partial<SettingsData>) => {
    if (!settings) return;
    const next = { ...settings, ...patch };
    setSettings(next);
    setSaved("");
    setError(null);
    try {
      const back = await services.settingsSet(next);
      if (!alive.current) return;
      setSettings(back);
      setSaved("Enregistré");
    } catch (e) {
      if (alive.current) setError(messageOf(e));
    }
  }, [services, settings]);

  const select = (id: SectionId) => {
    setSection(id);
    setSaved("");
  };

  const onTabKey = (e: KeyboardEvent<HTMLButtonElement>, i: number) => {
    let n = i;
    if (e.key === "ArrowDown" || e.key === "ArrowRight") n = (i + 1) % SECTIONS.length;
    else if (e.key === "ArrowUp" || e.key === "ArrowLeft") n = (i + SECTIONS.length - 1) % SECTIONS.length;
    else if (e.key === "Home") n = 0;
    else if (e.key === "End") n = SECTIONS.length - 1;
    else return;
    e.preventDefault();
    select(SECTIONS[n].id);
    tabRefs.current[SECTIONS[n].id]?.focus();
  };

  const [netBusy, setNetBusy] = useState(false);
  const [netRes, setNetRes] = useState<NetVerdict | null>(null);
  const runTest = async () => {
    if (netBusy) return;
    setNetBusy(true);
    setNetRes(null);
    setNetMsg("Test en cours… (quelques secondes)");
    try {
      if (testConnection) setNetMsg(await testConnection());
      else { setNetRes(netVerdict(await services.netTest())); setNetMsg(""); }
    } catch (e) {
      setNetMsg(messageOf(e));
    } finally {
      setNetBusy(false);
    }
  };

  const { confirmClear, setConfirmClear, cacheMsg, cacheBytes, clearing, doClear } = useCacheClear(services, section, alive);

  // Réglages Java : enregistrés à la sortie du champ, seulement s'ils sont valides et modifiés.
  const javaError = validateJavaPath(javaPath) ?? undefined;
  const ramNum = Number(ram);
  const ramError = ram.trim() === "" ? "Indique une mémoire en Mo." : validateRam(ramNum) ?? undefined;
  const commitJava = () => {
    if (!settings || javaError) return;
    const next = javaPath.trim() === "" ? null : javaPath.trim();
    if (next !== (settings.java_path ?? null)) void update({ java_path: next });
  };
  const hotkeyError = validateHotkey(hotkey) ?? undefined;
  const commitHotkey = () => {
    if (!settings || hotkeyError) return;
    const next = hotkey.trim();
    if (next !== (settings.overlay_hotkey || DEFAULT_HOTKEY)) void update({ overlay_hotkey: next });
  };
  const ramAuto = settings ? settings.default_ram_mb === RAM_AUTO_MB : true;
  const commitRam = () => {
    if (!settings || ramAuto || ramError) return;
    if (ramNum !== settings.default_ram_mb) void update({ default_ram_mb: ramNum });
  };
  // Passer en manuel reprend la dernière valeur saisie (4 Go au départ) ; revenir à « Automatique » la garde en réserve.
  const toggleRamAuto = (auto: boolean) => {
    if (!settings) return;
    if (auto) void update({ default_ram_mb: RAM_AUTO_MB });
    else if (!ramError) void update({ default_ram_mb: ramNum });
    else { setRam(String(RAM_MANUAL_START_MB)); void update({ default_ram_mb: RAM_MANUAL_START_MB }); }
  };
  const ramTooHigh = !ramAuto && !ramError && sysRam !== null && ramNum > sysRam * RAM_WARN_SHARE;

  // Focus initial dans la confirmation (bouton le moins destructeur), restitué à la fermeture.
  useEffect(() => {
    if (!confirmClear) return;
    const opener = document.activeElement as HTMLElement | null;
    cancelClearRef.current?.focus();
    return () => { if (opener?.isConnected) opener.focus(); };
  }, [confirmClear]);

  // Échap : ferme d'abord la confirmation, sinon revient en arrière.
  useEffect(() => {
    const onEsc = (e: globalThis.KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      const t = e.target as HTMLElement | null;
      if (t && /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName) && (t as HTMLInputElement).type !== "checkbox") return;
      e.preventDefault();
      if (confirmClear) setConfirmClear(false);
      else backRef.current();
    };
    document.addEventListener("keydown", onEsc);
    return () => document.removeEventListener("keydown", onEsc);
  }, [confirmClear]);

  const dis = !settings;
  const idx = SECTIONS.findIndex((s) => s.id === section);
  const panel = (id: SectionId) => ({
    role: "tabpanel" as const, id: `${uid}-p-${id}`, "aria-labelledby": `${uid}-tab-${id}`, className: "set-panel enter", hidden: section !== id,
  });

  return (
    <div className="set screen">
      <nav className="set-nav">
      <h1 ref={h1} tabIndex={-1} className="enter">Paramètres</h1>
      <div role="tablist" aria-label="Sections des réglages" aria-orientation="vertical" className="set-tabs enter" style={{ "--i": 1 } as CSSProperties}>
        {SECTIONS.map((s, i) => (
          <button
            key={s.id}
            type="button"
            role="tab"
            id={`${uid}-tab-${s.id}`}
            aria-selected={section === s.id}
            aria-controls={`${uid}-p-${s.id}`}
            tabIndex={section === s.id ? 0 : -1}
            className="set-tab"
            ref={(el) => { tabRefs.current[s.id] = el; }}
            onClick={() => select(s.id)}
            onKeyDown={(e) => onTabKey(e, i)}
          ><Icon d={SECTION_ICONS[s.id]} size={20} />{s.label}</button>
        ))}
      </div>
      </nav>
      <div className="set-main">
      <div className="set-head">
        <h2 className="set-title">{SECTIONS[idx].label}</h2>
        <div className="set-status" role="status" aria-live="polite">{saved}</div>
      </div>
      {error && <p className="set-error" role="alert">{error}</p>}

      <div {...panel("compte")}>
        <Accounts onError={setError} />
        <IdentityBackup />
      </div>

      <div {...panel("amis")}>
        {section === "amis" && <>
          <Requests onAnswered={(accepted) => { if (accepted) setFriendsRev((n) => n + 1); }} />
          <FriendsList refreshKey={friendsRev} />
          <div className="fr-cards">
            <Card as="div" className="fr-card"><Add /></Card>
            <Card as="div" className="fr-card"><MyCode /></Card>
          </div>
        </>}
      </div>

      <div {...panel("reseau")}>
        <p className="set-sub">Cubelink se connecte à tes amis en direct, sans serveur intermédiaire. Pour que deux amis puissent se joindre, au moins l'un des deux doit être joignable (IPv6 ou port ouvert sur la box).</p>
        <Card className="set-list">
          <div className="set-row">
            <div className="set-txt">
              <b>Ta connexion avec tes amis</b>
              <div role="status" aria-live="polite">
                {netRes ? <NetResult v={netRes} /> : <span className="set-net-msg">{netMsg || "Aucun test effectué pour l'instant."}</span>}
              </div>
            </div>
            <Button variant="secondary" disabled={netBusy} onClick={() => void runTest()}>{netBusy ? "Test en cours…" : "Tester ma connexion"}</Button>
          </div>
          <label className="set-row" style={{ cursor: "pointer" }}>
            <div className="set-txt"><b>Ouvrir mon monde au réseau local automatiquement</b><span>Quand tu entres dans un monde solo, Cubelink l'ouvre pour que tes amis puissent te rejoindre. Appliqué au prochain lancement du jeu.</span></div>
            <input type="checkbox" className="set-check" disabled={dis} checked={settings?.lan_auto !== false} onChange={(e) => void update({ lan_auto: e.target.checked })} />
          </label>
          <label className="set-row" style={{ cursor: "pointer" }}>
            <div className="set-txt"><b>Laisser tous mes amis rejoindre mes mondes solo sans invitation</b><span>Quand ton monde s'ouvre, tous tes amis en ligne sont invités d'office. Désactivé : seuls les amis que tu invites, ou dont tu acceptes la demande, entrent.</span></div>
            <input type="checkbox" className="set-check" disabled={dis} checked={!!settings?.open_to_all_friends} onChange={(e) => void update({ open_to_all_friends: e.target.checked })} />
          </label>
          <label className="set-row" style={{ cursor: "pointer" }}>
            <div className="set-txt"><b>Serveurs de groupe (expérimental)</b><span>Des mondes partagés qui vivent même quand tu es hors ligne. Pas encore éprouvé avec de vrais serveurs : désactivé par défaut.</span></div>
            <input type="checkbox" className="set-check" disabled={dis || hearthOn === null} checked={!!hearthOn} onChange={(e) => void toggleHearth(e.target.checked)} />
          </label>
          <label className="set-row" style={{ cursor: "pointer" }}>
            <div className="set-txt"><b>Lancer Cubelink au démarrage de l'ordinateur</b><span>Cubelink démarre en arrière-plan pour que tes amis puissent toujours te rejoindre. Fermer la fenêtre le garde ouvert dans la zone de notification&nbsp;; pour le quitter, clic droit sur son icône puis «&nbsp;Quitter Cubelink&nbsp;».</span></div>
            <input type="checkbox" className="set-check" disabled={dis} checked={settings?.start_with_os !== false} onChange={(e) => void update({ start_with_os: e.target.checked })} />
          </label>
        </Card>
        <Card as="section" aria-label="Raccourci jeu et launcher" className="set-field">
          {stageSupported && (
            <label className="set-row" style={{ cursor: "pointer" }}>
              <div className="set-txt"><b>Jeu intégré</b><span>Le jeu s'affiche dans la fenêtre de Cubelink. Désactive si le jeu ne s'affiche pas correctement. Appliqué au prochain lancement du jeu. Sous Linux, il faut aussi quitter Cubelink (clic droit sur son icône dans la zone de notification, puis « Quitter Cubelink ») et le relancer : fermer la fenêtre ne suffit pas.</span></div>
              <input type="checkbox" className="set-check" disabled={dis} checked={settings?.embedded_game !== false} onChange={(e) => void update({ embedded_game: e.target.checked })} />
            </label>
          )}
          <label className="set-row" style={{ cursor: "pointer" }}>
            <div className="set-txt"><b>Raccourci jeu et launcher</b><span>Pendant une partie, un raccourci bascule entre le jeu et le launcher (écran Amis : invitations, rejoindre un ami), même quand le jeu a le clavier.</span></div>
            <input type="checkbox" className="set-check" disabled={dis} checked={settings?.overlay_enabled !== false} onChange={(e) => void update({ overlay_enabled: e.target.checked })} />
          </label>
          <Field
            label="Raccourci du panneau"
            hint={embeddedOff
              ? "Indisponible : le panneau s'ouvre par-dessus le jeu intégré. Active « Jeu intégré » pour t'en servir."
              : "Exemple : Ctrl+Shift+C. Windows et Linux (X11) : le jeu est affiché dans la fenêtre du launcher."}
            error={embeddedOff ? undefined : hotkeyError}
          >
            {(p) => (
              <Input {...p} type="text" autoComplete="off" spellCheck={false} disabled={dis || embeddedOff || settings?.overlay_enabled === false}
                value={hotkey} onChange={(e) => setHotkey(e.target.value)} onBlur={commitHotkey}
                onKeyDown={(e) => { if (e.key === "Enter") commitHotkey(); }} />
            )}
          </Field>
        </Card>
        <details className="set-more">
          <summary>En savoir plus</summary>
          <p>Il n'y a plus de serveur intermédiaire&nbsp;: si ni toi ni ton ami n'êtes joignables (réseau très fermé, sans IPv6 ni UPnP), vous ne pourrez pas vous connecter, en attendant la découverte par DHT Mainline et les relais Cubelink (prévus).</p>
        </details>
      </div>

      <div {...panel("java")}>
        <p className="set-sub">Valeurs proposées pour toutes les instances qui n'ont pas les leurs.</p>
        <Card className="set-two">
          <div style={{ gridColumn: "1 / -1" }}>
            <label className="set-row" style={{ cursor: "pointer" }}>
              <div className="set-txt">
                <b>Mémoire automatique (recommandé)</b>
                <span>
                  Cubelink choisit à chaque lancement selon le nombre de mods et la mémoire de ton PC
                  {sysRam !== null ? ` (≈\u00a0${gbLabel(sysRam)} sur ce PC)` : ""}. S'applique aux instances réglées sur «&nbsp;Valeur des paramètres&nbsp;», dont les mondes de tes amis.
                </span>
              </div>
              <input type="checkbox" className="set-check" disabled={dis} checked={ramAuto} onChange={(e) => toggleRamAuto(e.target.checked)} />
            </label>
          </div>
          <Field label="Mémoire par défaut (Mo)" error={ramAuto ? undefined : ramError} hint={ramAuto ? "Décoche « Mémoire automatique » pour choisir une valeur toi-même." : "Utilisée par toutes les instances réglées sur « Valeur des paramètres », dont les mondes de tes amis."}>
            {(p) => (
              <Input {...p} type="number" inputMode="numeric" min={RAM_MIN_MB} max={RAM_MAX_MB} step={256} disabled={dis || ramAuto}
                value={ram} onChange={(e) => setRam(e.target.value)} onBlur={commitRam}
                onKeyDown={(e) => { if (e.key === "Enter") commitRam(); }} />
            )}
          </Field>
          <div role="status" aria-live="polite" style={{ gridColumn: "1 / -1" }}>
            {ramTooHigh && sysRam !== null && (
              <p className="set-hint">
                Attention&nbsp;: {gbLabel(ramNum)} dépassent 75&nbsp;% de la mémoire de ce PC ({gbLabel(sysRam)}). Windows risque de ralentir, voire de fermer le jeu. Repasse en «&nbsp;Mémoire automatique&nbsp;» si tu hésites.
              </p>
            )}
          </div>
          <Field label="Chemin de Java" hint="Facultatif. Utilisé seulement si sa version convient à Minecraft ; sinon Cubelink choisit et installe la bonne. Laisse vide si tu ne sais pas." error={javaError}>
            {(p) => (
              <Input {...p} type="text" spellCheck={false} autoComplete="off" disabled={dis}
                value={javaPath} onChange={(e) => setJavaPath(e.target.value)} onBlur={commitJava}
                onKeyDown={(e) => { if (e.key === "Enter") commitJava(); }} />
            )}
          </Field>
        </Card>
      </div>

      <div {...panel("stockage")}>
        <Card className="set-list">
          <div className="set-row">
            <div className="set-txt"><b>Cache de mods</b><span>{cacheBytes === null ? "Fichiers partagés entre tes instances." : cacheBytes > 0 ? `Fichiers partagés entre tes instances. Libère ${formatBytes(cacheBytes)}.` : "Rien à libérer pour l’instant : le cache sert à tes instances ou vient d’être téléchargé."}</span></div>
            <Button variant="secondary" aria-expanded={confirmClear} disabled={cacheBytes === 0} onClick={() => setConfirmClear(true)}>Vider le cache…</Button>
          </div>
          <label className="set-row" style={{ cursor: "pointer" }}>
            <div className="set-txt"><b>Envoyer des mods à mes amis</b><span>Mods et réglages de ton instance, pour les amis que tu as acceptés.</span></div>
            <input type="checkbox" className="set-check" disabled={dis} checked={settings?.share_mods ?? true} onChange={(e) => void update({ share_mods: e.target.checked })} />
          </label>
        </Card>
        {confirmClear && (
          <div role="alertdialog" aria-labelledby={`${uid}-clr`} className="set-alert enter">
            <strong id={`${uid}-clr`}>Vider le cache de mods&nbsp;?</strong>
            <span className="set-hint">{cacheBytes !== null && cacheBytes > 0 ? `Libère ${formatBytes(cacheBytes)}. ` : ""}Seuls les fichiers que plus aucune de tes instances n'utilise sont supprimés : tes instances, leurs mods et tes mondes ne sont pas touchés. Si tu en as de nouveau besoin, ils seront retéléchargés.</span>
            <div className="set-acts">
              <Button variant="danger" disabled={clearing} onClick={() => void doClear()}>Vider le cache</Button>
              <Button variant="secondary" ref={cancelClearRef} onClick={() => setConfirmClear(false)}>Annuler</Button>
            </div>
          </div>
        )}
        <div role="status" aria-live="polite" className="set-hint">{cacheMsg}</div>
        <details className="set-more">
          <summary>En savoir plus</summary>
          <p>Les amis que tu as acceptés peuvent récupérer chez toi les mods et les réglages (fichiers de configuration) de ton instance quand ils te rejoignent. Ta sauvegarde n'est pas concernée. Vérifie tes fichiers de configuration si tu y as mis des mots de passe. Cela utilise ta bande passante.</p>
        </details>
      </div>

      <div {...panel("apropos")}>
        <AboutPanel />
      </div>
      </div>
    </div>
  );
}
