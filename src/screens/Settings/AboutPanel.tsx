// Onglet « À propos » des réglages : version, mises à jour, mentions et licences des ressources.
import { Card } from "../../ui";
import { Logo } from "../Login/Logo";
import { UpdateSection } from "./UpdateSection";

export function AboutPanel() {
  return (
    <>
    <Card className="set-about">
      <Logo width={40} />
      <div><b>Cubelink</b><span>Launcher Minecraft pour jouer avec tes amis</span></div>
      <a className="cl-btn cl-btn-secondary set-linkbtn" href="#/legal">Mentions légales</a>
    </Card>
    <UpdateSection />
    <p style={{ margin: 0, color: "var(--muted)", lineHeight: 1.6 }}>Cubelink est un projet indépendant. Il n'est pas un produit Minecraft officiel, n'est pas approuvé par Mojang ou Microsoft et n'est pas associé à eux.</p>
    <div>
      <details className="set-more">
        <summary>Images (licence OGA-BY&nbsp;3.0 et CC0)</summary>
        <p style={{ marginBottom: 12 }}>«&nbsp;Moon and Sea Pixel Art Background&nbsp;» par CraftPix.net 2D Game Assets, <a className="set-lnk" href="https://opengameart.org/content/moon-and-sea-pixel-art-background" target="_blank" rel="noopener noreferrer" style={{ wordBreak: "break-all" }}>https://opengameart.org/content/moon-and-sea-pixel-art-background</a>, licence <a className="set-lnk" href="https://opengameart.org/content/oga-by-30-faq" target="_blank" rel="noopener noreferrer">OGA-BY&nbsp;3.0</a>. Modifié&nbsp;: converti en JPEG ; recadré pour la vignette «&nbsp;Créer un monde&nbsp;».</p>
        <p>Autres illustrations (CC0), via OpenGameArt.org&nbsp;: «&nbsp;City Parallax pixel art&nbsp;» par Gustavo Saraiva, «&nbsp;City Scrollable Background Pixel Art&nbsp;» par Quantiset, «&nbsp;Desert Forest&nbsp;» par LLGD, «&nbsp;RPG portraits&nbsp;» par Buch. Aucune ressource Minecraft ou Mojang n'est utilisée.</p>
      </details>
      <details className="set-more">
        <summary>Polices (SIL Open Font License&nbsp;1.1)</summary>
        <p>Polices Inter (The Inter Project Authors) et Montserrat (The Montserrat Project Authors), sous licence <a className="set-lnk" href="https://openfontlicense.org/" target="_blank" rel="noopener noreferrer">SIL Open Font License&nbsp;1.1</a>.</p>
      </details>
    </div>
    </>
  );
}
