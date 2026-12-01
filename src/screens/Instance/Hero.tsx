// En-tête de la page d'instance : bannière, icône, titre et métadonnées.
import type { Instance } from "../../services";
import { useArtImage } from "../Main/artImage";

export function Hero({ services, inst }: { services: Parameters<typeof useArtImage>[0]; inst: Instance }) {
  const shot = useArtImage(services, inst.id, inst.art?.screenshots[0] ?? null, false, 1280);
  const icon = useArtImage(services, inst.id, shot.status === "error" || !inst.art?.screenshots[0] ? inst.art?.icon : null, false);
  const src = shot.status === "ready" ? shot.src : icon.status === "ready" ? icon.src : null;
  if (!src) return null;
  return (
    <div className={`ipg-hero${shot.status === "ready" ? "" : " is-icon"}`} aria-hidden="true">
      <img src={src} alt="" onError={shot.status === "ready" ? shot.markError : icon.markError} />
    </div>
  );
}

/**
 * Description complète du modpack (page Modrinth / CurseForge), HTML nettoyé côté Rust (ammonia) :
 * pas de script ni d'attribut d'événement, liens en target=_blank ouverts dans le navigateur par externalLinks.
 */
