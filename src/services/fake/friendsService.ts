// Amis et demandes d'ami simulés.
import type { FakeContext } from "./context";
import type { FakeControls } from "./options";
import type { Services } from "../types";
import { NOW, hex, verifyCode } from "./samples";

type Keys =
  | "friendMyCode" | "friendMyLink" | "friendTakePendingLink" | "friendRegenerateCode" | "friendList"
  | "friendInvite" | "friendSendRequest" | "friendCancelRequest" | "friendRefreshFromCode" | "friendRequests"
  | "friendAccept" | "friendRefuse" | "friendRefuseAll" | "friendRemove" | "friendSetTrust" | "answerSentRequest"
  | "openFriendLink" | "expireRequest" | "onFriendPresence" | "onFriendLink" | "onFriendRequest"
  | "onFriendRequestRemoved" | "onFriendAccepted" | "onFriendRefused" | "onFriendRequestExpired"
  | "onFriendCodeChanged";

export function friendsService(c: FakeContext): Pick<Services & FakeControls, Keys> {
  const { box, sentRequests, friends, gameCalls, listeners, setGuests, sub, emit } = c;

  return {
    friendMyCode: async () => `mcl2-${hex(box.codeN * 7, 24)}`,
    friendMyLink: async () => `cubelink://add/mcl2-${hex(box.codeN * 7, 24)}`,
    friendTakePendingLink: async () => { const l = box.pendingLink; box.pendingLink = null; return l; },
    friendRegenerateCode: async () => { box.codeN += 1; return `mcl2-${hex(box.codeN * 7, 24)}`; },
    friendList: async () => friends.map((f) => ({ friend: { ...f.friend }, presence: f.presence, in_game: f.in_game, last_seen: f.last_seen })),
    friendInvite: async (pk) => {
      if (!friends.some((f) => f.friend.public_key === pk)) throw new Error("Ami introuvable.");
      const nowSec = Math.floor(Date.now() / 1000);
      if (box.hostGuests.some((g) => g.public_key === pk && g.origin === "invite" && !g.entered && (g.expires_at ?? 0) > nowSec)) {
        throw new Error("invitation déjà envoyée : elle attend que ton ami la rejoigne");
      }
      gameCalls.push({ kind: "invite", arg: pk });
      setGuests([...box.hostGuests.filter((g) => g.public_key !== pk), { public_key: pk, origin: "invite", entered: false, expires_at: nowSec + 300 }]);
    },
    friendSendRequest: async (code) => {
      // Comme `friend_code::parse` : le lien cubelink://add/<code> (ou l'ancien launcher://add/) vaut le code.
      const bare = code.trim().replace(/^(cubelink|launcher):\/\/add\//i, "").replace(/\/$/, "");
      if (!/^mcl2-[0-9a-z-]{8,}$/i.test(bare)) throw new Error("Code ami invalide.");
      const key = bare.toLowerCase();
      if (sentRequests.has(key)) throw new Error("Une demande est déjà en cours pour ce pair.");
      sentRequests.add(key);
      return verifyCode(code.length);
    },
    friendCancelRequest: async (code) => { sentRequests.delete(code.trim().replace(/^(cubelink|launcher):\/\/add\//i, "").replace(/\/$/, "").toLowerCase()); },
    friendRefreshFromCode: async (code) => {
      const bare = code.trim().replace(/^(cubelink|launcher):\/\/add\//i, "").replace(/\/$/, "");
      if (!/^mcl2-[0-9a-z-]{8,}$/i.test(bare)) throw new Error("Code ami invalide.");
      const friend = friends[0];
      if (!friend) throw new Error("Cette personne n'est pas encore dans tes amis : envoie-lui une demande.");
      return friend.friend.name;
    },
    friendRequests: async ({ offset, limit, query }) => {
      const q = query?.trim().toLowerCase();
      const all = q ? box.requests.filter((r) => r.name.toLowerCase().includes(q)) : box.requests;
      return { items: all.slice(offset, offset + limit), total: all.length };
    },
    friendAccept: async (pk) => {
      const r = box.requests.find((x) => x.public_key === pk);
      if (!r) throw new Error("Demande introuvable.");
      box.requests = box.requests.filter((x) => x !== r);
      friends.push({
        friend: { public_key: r.public_key, name: r.name, trust: "ask", added_at: NOW },
        presence: "offline", in_game: false, last_seen: null,
      });
    },
    friendRefuse: async (pk) => {
      if (!box.requests.some((x) => x.public_key === pk)) throw new Error("Demande introuvable.");
      box.requests = box.requests.filter((x) => x.public_key !== pk);
    },
    friendRefuseAll: async () => { const n = box.requests.length; box.requests = []; return n; },
    friendRemove: async (pk) => {
      const i = friends.findIndex((f) => f.friend.public_key === pk);
      if (i >= 0) friends.splice(i, 1);
    },
    friendSetTrust: async (pk, trust) => {
      const f = friends.find((x) => x.friend.public_key === pk);
      if (!f) throw new Error("cet ami est inconnu");
      f.friend.trust = trust;
    },

    answerSentRequest: (code, answer, name = "Alex") => {
      const key = code.trim().toLowerCase();
      if (!sentRequests.delete(key)) return;
      if (answer === "accepted") {
        friends.push({
          friend: { public_key: key, name, trust: "ask", added_at: NOW },
          presence: "offline", in_game: false, last_seen: null,
        });
        emit(listeners.accepted, { public_key: key, name });
      } else if (answer === "refused") emit(listeners.refused, { public_key: key });
      else emit(listeners.expired, { public_key: key });
    },
    openFriendLink: (link, opts) => {
      box.pendingLink = link;
      if (!opts?.pending) emit(listeners.link, undefined);
    },
    expireRequest: (pk) => {
      box.requests = box.requests.filter((x) => x.public_key !== pk);
      emit(listeners.requestRemoved, { public_key: pk });
    },
    onFriendPresence: (cb) => sub(listeners.presence, cb),
    onFriendLink: (cb) => sub(listeners.link, cb),
    onFriendRequest: (cb) => sub(listeners.request, cb),
    onFriendRequestRemoved: (cb) => sub(listeners.requestRemoved, cb),
    onFriendAccepted: (cb) => sub(listeners.accepted, cb),
    onFriendRefused: (cb) => sub(listeners.refused, cb),
    onFriendRequestExpired: (cb) => sub(listeners.expired, cb),
    onFriendCodeChanged: (cb) => sub(listeners.codeChanged, () => cb()),
  };
}
