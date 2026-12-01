// Cache de mods : taille connue, confirmation et vidage (la taille se calcule en ouvrant « Stockage »).
import { useCallback, useEffect, useState, type RefObject } from "react";
import type { Services } from "../../services/types";
import { formatBytes } from "../Install/format";
import { messageOf } from "./messageOf";
import type { SectionId } from "./sections";

export function useCacheClear(services: Services, section: SectionId, alive: RefObject<boolean>) {
  const [confirmClear, setConfirmClear] = useState(false);
  const [cacheMsg, setCacheMsg] = useState("");
  // Octets que « Vider » libérerait ; `null` tant qu'ils ne sont pas connus (ou si le calcul échoue : le bouton reste utilisable).
  const [cacheBytes, setCacheBytes] = useState<number | null>(null);
  const [clearing, setClearing] = useState(false);

  // La taille du cache se calcule en ouvrant « Stockage » (parcours des instances : pas à chaque affichage de l'écran).
  const refreshCache = useCallback(() => {
    services.cacheSize().then(
      (n) => { if (alive.current) setCacheBytes(n); },
      () => { if (alive.current) setCacheBytes(null); },
    );
  }, [services]);
  useEffect(() => { if (section === "stockage") refreshCache(); }, [section, refreshCache]);

  const doClear = async () => {
    if (clearing) return;
    setClearing(true);
    setCacheMsg("Vidage en cours…");
    try {
      const freed = await services.cacheClear();
      if (!alive.current) return;
      setCacheMsg(freed > 0 ? `Cache vidé : ${formatBytes(freed)} libérés.` : "Le cache était déjà vide.");
      setCacheBytes(0);
    } catch (e) {
      if (alive.current) setCacheMsg(messageOf(e));
    } finally {
      if (alive.current) { setClearing(false); setConfirmClear(false); }
    }
    if (alive.current) refreshCache();
  };

  return { confirmClear, setConfirmClear, cacheMsg, cacheBytes, clearing, doClear };
}
