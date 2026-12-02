// Sessions ouvertes par les amis : pastille de nombre, sessions actives, amis en jeu.
import type { FriendWithPresence, Invite } from "../../services";

export function badgeText(total: number): string {
  return total > 99 ? "99+" : String(total);
}

/** Parties en cours : une par ami qui héberge (invitation non expirée la plus récente). */
export function sessionsFrom(invites: Invite[], nowSec = Math.floor(Date.now() / 1000)): Invite[] {
  const byFriend = new Map<string, Invite>();
  for (const i of invites) {
    if (i.expires_at <= nowSec) continue;
    const cur = byFriend.get(i.public_key);
    if (!cur || i.received_at > cur.received_at) byFriend.set(i.public_key, i);
  }
  return [...byFriend.values()].sort((a, b) => b.received_at - a.received_at);
}

/** Amis « en partie » : invitation active ou ami en ligne dont Minecraft tourne (sans invitation, on peut le demander). */
export function playingKeysOf(friends: FriendWithPresence[], sessions: Invite[]): Set<string> {
  const keys = new Set(sessions.map((g) => g.public_key));
  for (const f of friends) if (f.presence === "online" && f.in_game) keys.add(f.friend.public_key);
  return keys;
}
