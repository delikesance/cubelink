// Invitations, demandes d'accès et invités de l'hôte simulés.
import type { FakeContext } from "./context";
import type { FakeControls } from "./options";
import type { Invite, JoinAnswer, JoinRequest, Services } from "../types";

type Keys =
  | "friendInvites" | "friendInviteDismiss" | "friendJoinRequest" | "friendJoinAsks" | "hostGuests"
  | "hostGuestRevoke" | "friendJoinRequestAnswer" | "friendJoinRequests" | "emitHostState" | "emitInvite"
  | "emitJoinRequest" | "setHostGuests" | "revokeCalls" | "setJoinAnswer" | "resolveJoinRequest" | "joinRequestCalls"
  | "hostState" | "onHostState" | "onFriendInvite" | "onFriendInvites" | "onFriendJoinRequest"
  | "onFriendJoinRequests" | "onFriendJoinAsks" | "onHostGuests";

export function joinRequestsService(c: FakeContext): Pick<Services & FakeControls, Keys> {
  const { box, friends, revokeCalls, joinHeld, joinRequestCalls, listeners, setGuests, setAsks, sub, emit } = c;

  return {
    friendInvites: async () => box.invites.map((i) => ({ ...i })),
    friendInviteDismiss: async (id) => {
      box.invites = box.invites.filter((i) => i.id !== id);
      emit(listeners.invites, box.invites.map((i) => ({ ...i })));
    },
    friendJoinRequest: async (pk) => {
      if (!friends.some((f) => f.friend.public_key === pk)) throw new Error("Ami introuvable.");
      joinRequestCalls.push({ kind: "ask", arg: pk });
      setAsks([...box.joinAsks.filter((k) => k !== pk), pk]);
      try {
        if (box.joinAnswer !== "hold") return box.joinAnswer;
        return await new Promise<JoinAnswer>((resolve) => { joinHeld.set(pk, resolve); });
      } finally {
        setAsks(box.joinAsks.filter((k) => k !== pk));
      }
    },
    friendJoinAsks: async () => [...box.joinAsks],
    hostGuests: async () => box.hostGuests.map((g) => ({ ...g })),
    hostGuestRevoke: async (pk) => {
      revokeCalls.push(pk);
      setGuests(box.hostGuests.filter((g) => g.public_key !== pk));
    },
    friendJoinRequestAnswer: async (pk, accept) => {
      joinRequestCalls.push({ kind: "answer", arg: pk, accept });
      if (!box.joinRequests.some((r) => r.public_key === pk)) throw new Error("Cette demande n'est plus valable.");
      box.joinRequests = box.joinRequests.filter((r) => r.public_key !== pk);
      emit(listeners.joinRequests, box.joinRequests.map((r) => ({ ...r })));
    },
    friendJoinRequests: async () => box.joinRequests.map((r) => ({ ...r })),
    emitHostState: (e) => emit(listeners.host, e),
    emitInvite: (p) => {
      box.inviteN += 1;
      const f = friends.find((x) => x.friend.public_key === p.public_key);
      const inv: Invite = {
        id: `inv-${box.inviteN}`, name: f?.friend.name ?? "Ami", world_name: "Monde de survie", minecraft: "1.21.1",
        received_at: Math.floor(Date.now() / 1000), expires_at: Math.floor(Date.now() / 1000) + 600, pack: null, world_icon: null, ...p,
      };
      box.invites = [...box.invites, inv];
      emit(listeners.invite, { ...inv });
      emit(listeners.invites, box.invites.map((i) => ({ ...i })));
      return { ...inv };
    },
    emitJoinRequest: (p) => {
      const f = friends.find((x) => x.friend.public_key === p.public_key);
      const now = Math.floor(Date.now() / 1000);
      const r: JoinRequest = { name: f?.friend.name ?? "Ami", received_at: now, expires_at: now + 120, ...p };
      box.joinRequests = [...box.joinRequests.filter((x) => x.public_key !== r.public_key), r];
      emit(listeners.joinRequest, { ...r });
      emit(listeners.joinRequests, box.joinRequests.map((x) => ({ ...x })));
      return { ...r };
    },
    setHostGuests: (guests) => setGuests(guests.map((g) => ({ ...g }))),
    revokeCalls,
    setJoinAnswer: (a) => { box.joinAnswer = a; },
    resolveJoinRequest: (pk, a) => {
      const res = joinHeld.get(pk);
      joinHeld.delete(pk);
      res?.(a);
    },
    joinRequestCalls,
    hostState: async () => null,
    onHostState: (cb) => sub(listeners.host, cb),
    onFriendInvite: (cb) => sub(listeners.invite, cb),
    onFriendInvites: (cb) => sub(listeners.invites, cb),
    onFriendJoinRequest: (cb) => sub(listeners.joinRequest, cb),
    onFriendJoinRequests: (cb) => sub(listeners.joinRequests, cb),
    onFriendJoinAsks: (cb) => sub(listeners.joinAsks, cb),
    onHostGuests: (cb) => sub(listeners.hostGuests, cb),
  };
}
