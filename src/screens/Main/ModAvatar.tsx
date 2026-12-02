// Pastille d'un mod : icône du fichier ou initiale.
import { useEffect, useRef, useState } from "react";
import type { Services } from "../../services";
import { avatarColors } from "./accent";
import { enabledName } from "./modsFormat";

const initial = (f: string) => (f.replace(/^[^A-Za-z0-9]+/, "")[0] ?? "?").toUpperCase();

/** Icônes déjà lues (instance|fichier activé → data URL ou null), partagées entre les ouvertures du panneau. */
const iconCache = new Map<string, string | null>();

/** Pastille d'un mod : son icône (lue dans le .jar quand la ligne devient visible), sinon son initiale. */
export function ModAvatar({ services, instanceId, file }: { services: Services; instanceId: string; file: string }) {
  const key = `${instanceId}|${enabledName(file)}`;
  const [src, setSrc] = useState<string | null | undefined>(() => iconCache.get(key));
  const ref = useRef<HTMLSpanElement>(null);
  useEffect(() => {
    if (iconCache.has(key)) { setSrc(iconCache.get(key)); return; }
    const el = ref.current;
    let alive = true;
    const load = () => services.modsIcon(instanceId, file).then(
      (u) => { iconCache.set(key, u); if (alive) setSrc(u); },
      () => { iconCache.set(key, null); if (alive) setSrc(null); },
    );
    if (!el || typeof IntersectionObserver === "undefined") { void load(); return () => { alive = false; }; }
    const io = new IntersectionObserver((es) => { if (es.some((e) => e.isIntersecting)) { io.disconnect(); void load(); } }, { rootMargin: "200px" });
    io.observe(el);
    return () => { alive = false; io.disconnect(); };
  }, [services, instanceId, file, key]);
  const c = avatarColors(null, file);
  return src ? (
    <span ref={ref} className="dr-av has-img" aria-hidden="true"><img src={src} alt="" onError={() => { iconCache.set(key, null); setSrc(null); }} /></span>
  ) : (
    <span ref={ref} className="dr-av" aria-hidden="true" style={{ background: c.bg, color: c.ink }}>{initial(file)}</span>
  );
}
