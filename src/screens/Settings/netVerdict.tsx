// Verdict lisible du test de connexion : niveau, résumé et points vérifiés.
import { type ReactNode } from "react";
import type { NetTest } from "../../services/types";

type NetTone = "ok" | "warn" | "danger" | "neutral";
/** Un point vérifié : `ok` null = non mesuré ou sans objet. */
interface NetCheck { label: string; ok: boolean | null; detail: string }
/** Verdict lisible d'un coup d'œil : niveau (couleur + icône + mot), ce que ça change, puis le détail. */
export interface NetVerdict { tone: NetTone; label: string; summary: string; checks: NetCheck[] }

/**
 * Aucun relais ni serveur tiers : tes amis ne te joignent que par une adresse directe (IPv6 globale, IPv4 publique ou
 * port ouvert sur ta box). On ne peut pas vérifier depuis l'appareil qu'un pare-feu ne la filtre pas : d'où
 * « probablement ». Sans aucune de ces adresses, un ami joignable peut quand même te rejoindre : les sondes de présence
 * sortantes (`p2p/src/presence.rs`) gardent un passage ouvert dans tes NAT vers son adresse. Seuls deux amis tous deux
 * dans ce cas ne peuvent pas se connecter.
 */
export function netVerdict(t: NetTest): NetVerdict {
  const checks: NetCheck[] = [
    { label: "Adresse IPv6", ok: t.ipv6, detail: t.ipv6 ? "publique, disponible" : "indisponible chez ton fournisseur ou sur ta box" },
    { label: "Adresse IPv4 publique", ok: t.ipv4_public, detail: t.ipv4_public ? "portée directement par ton appareil" : "non (derrière une box ou un CGNAT)" },
    { label: "Port ouvert sur la box", ok: t.port_mapped, detail: t.port_mapped ? "ouvert automatiquement (UPnP)" : "non ouvert (UPnP, NAT-PMP et PCP absents ou désactivés)" },
  ];
  const v = (tone: NetTone, label: string, summary: string): NetVerdict => ({ tone, label, summary, checks });
  if (t.port_mapped) {
    return v("ok", "Joignable", "Ta box a ouvert le port : tes amis peuvent se connecter directement à toi, sans serveur intermédiaire.");
  }
  if (t.ipv6 || t.ipv4_public) {
    return v("ok", "Probablement joignable", "Tu as une adresse publique : tes amis devraient pouvoir se connecter directement à toi, sauf si un pare-feu la bloque.");
  }
  return v("warn", "Joignable sous condition", "Pas d'adresse publique ni de port ouvert : un ami peut quand même te rejoindre s'il est lui-même joignable, car Cubelink garde un passage ouvert avec lui. Entre deux amis dans ton cas, la connexion échoue. Active l'UPnP sur ta box ou l'IPv6 pour être joignable par tous.");
}

/** Icônes Iconoir (trait) : réussite, avertissement, échec, non mesuré. */
const NET_ICONS: Record<NetTone, ReactNode> = {
  ok: <path d="M7 12.5l3 3 7-7M12 22c5.523 0 10-4.477 10-10S17.523 2 12 2 2 6.477 2 12s4.477 10 10 10z" />,
  warn: <path d="M12 8v4M12 16.01l.01-.011M12 22c5.523 0 10-4.477 10-10S17.523 2 12 2 2 6.477 2 12s4.477 10 10 10z" />,
  danger: <path d="M9.172 14.828L12.001 12m2.828-2.828L12.001 12m0 0L9.172 9.172M12.001 12l2.828 2.828M12 22c5.523 0 10-4.477 10-10S17.523 2 12 2 2 6.477 2 12s4.477 10 10 10z" />,
  neutral: <path d="M8 12h8M12 22c5.523 0 10-4.477 10-10S17.523 2 12 2 2 6.477 2 12s4.477 10 10 10z" />,
};

function NetIcon({ tone, size = 18 }: { tone: NetTone; size?: number }) {
  return (
    <svg className={`set-net-ic set-net-${tone}`} width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      {NET_ICONS[tone]}
    </svg>
  );
}

export function NetResult({ v }: { v: NetVerdict }) {
  return (
    <div className="set-net">
      <div className="set-net-head">
        <span className={`set-net-pill set-net-${v.tone}`}><NetIcon tone={v.tone} size={16} />{v.label}</span>
        <span className="set-net-sum">{v.summary}</span>
      </div>
      <ul className="set-net-checks">
        {v.checks.map((c) => (
          <li key={c.label}>
            <NetIcon tone={c.ok === null ? "neutral" : c.ok ? "ok" : "warn"} size={16} />
            <span className="set-net-lbl">{c.label}</span>
            <span className="set-net-det">{c.detail}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}
