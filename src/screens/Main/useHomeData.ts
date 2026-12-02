// Données de l'accueil : modpacks, amis (présence), demandes, état d'hôte, rechargés sur les événements du service.
import { useEffect, useState } from "react";
import type { FriendWithPresence, HostState, Instance, Services } from "../../services/types";

export function useHomeData(services: Services) {
  const [instances, setInstances] = useState<Instance[] | null>(null);
  const [requests, setRequests] = useState<number | null>(null);
  const [friends, setFriends] = useState<FriendWithPresence[]>([]);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [host, setHost] = useState<HostState | null>(null);

  useEffect(() => {
    let alive = true;
    services.instancesList().then(
      (list) => { if (alive) setInstances(list); },
      (e: unknown) => { if (alive) { setInstances([]); setLoadError(e instanceof Error ? e.message : String(e)); } },
    );
    services.friendRequests({ offset: 0, limit: 1 }).then(
      (p) => { if (alive) setRequests(p.total); },
      () => {},
    );
    services.friendList().then((l) => { if (alive) setFriends(l); }, () => {});
    return () => { alive = false; };
  }, [services]);

  useEffect(() => services.onFriendPresence((e) => {
    const now = Math.floor(Date.now() / 1000);
    setFriends((l) => l.map((f) => (f.friend.public_key === e.public_key ? { ...f, presence: e.presence, in_game: e.in_game, last_seen: now } : f)));
  }), [services]);
  useEffect(() => {
    let alive = true;
    services.hostState().then((h) => { if (alive) setHost(h); }, () => {});
    const off = services.onHostState((h) => setHost(h));
    return () => { alive = false; off(); };
  }, [services]);
  useEffect(() => services.onFriendAccepted(() => {
    services.friendList().then((l) => setFriends(l), () => {});
  }), [services]);
  useEffect(() => services.onFriendRequest(() => setRequests((n) => (n ?? 0) + 1)), [services]);
  // Demande expirée ou annulée : on relit le total plutôt que de décrémenter à l'aveugle.
  useEffect(() => services.onFriendRequestRemoved(() => {
    services.friendRequests({ offset: 0, limit: 1 }).then((p) => setRequests(p.total), () => {});
  }), [services]);

  return { instances, setInstances, requests, friends, setFriends, loadError, host };
}
