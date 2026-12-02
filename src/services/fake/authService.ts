// Comptes Microsoft et hors ligne simulés.
import type { FakeContext } from "./context";
import type { FakeControls } from "./options";
import { validateOfflineName } from "../accounts";
import type { DeviceCode, Profile, Services } from "../types";
import { hex } from "./samples";

type Keys =
  | "authStatus" | "authBeginLogin" | "authPollLogin" | "authCancelLogin" | "authLogout" | "offlineAvailable"
  | "authOfflineLogin" | "authAccounts" | "authSwitch" | "authRemove" | "authSkinHead" | "skinHeadByName"
  | "onAuthState" | "onAccountsState";

export function authService(c: FakeContext): Pick<Services & FakeControls, Keys> {
  const { box, loginDelayMs, MS_ACCOUNTS, listeners, sub, profileOf, accountsState, commitAccounts } = c;

  return {
    authStatus: async () => profileOf(box.accounts.find((a) => a.id === box.active)),
    authBeginLogin: async (): Promise<DeviceCode> => ({
      user_code: "AB12CD34", verification_uri: "https://www.microsoft.com/link", expires_in: 900,
    }),
    authPollLogin: () => new Promise<Profile>((resolve) => {
      const done = () => {
        const known = box.accounts.filter((a) => a.kind === "online").length;
        const m = MS_ACCOUNTS[known % MS_ACCOUNTS.length];
        let acc = box.accounts.find((a) => a.kind === "online" && a.uuid === m.uuid);
        if (!acc) { acc = { id: `ms-${m.uuid}`, kind: "online", name: m.name, uuid: m.uuid }; box.accounts = [...box.accounts, acc]; }
        box.active = acc.id;
        commitAccounts();
        resolve(profileOf(acc)!);
      };
      if (loginDelayMs <= 0) done(); else setTimeout(done, loginDelayMs);
    }),
    authCancelLogin: async () => {},
    authLogout: async () => {
      box.accounts = box.accounts.filter((a) => a.id !== box.active);
      box.active = box.accounts[0]?.id ?? null;
      commitAccounts();
    },
    offlineAvailable: async () => true,
    authOfflineLogin: async (name) => {
      const n = name.trim();
      const err = validateOfflineName(n);
      if (err) throw new Error(err);
      const id = `off-${n.toLowerCase()}`;
      let acc = box.accounts.find((a) => a.id === id);
      if (!acc) { acc = { id, kind: "offline", name: n, uuid: `00000000-0000-3000-8000-${hex(n.length, 12)}` }; box.accounts = [...box.accounts, acc]; }
      box.active = acc.id;
      commitAccounts();
      return profileOf(acc)!;
    },
    authAccounts: async () => accountsState(),
    authSwitch: async (id) => {
      const acc = box.accounts.find((a) => a.id === id);
      if (!acc) throw new Error("Ce compte n'existe plus.");
      box.active = id;
      commitAccounts();
      return profileOf(acc)!;
    },
    authRemove: async (id) => {
      if (!box.accounts.some((a) => a.id === id)) throw new Error("Ce compte n'existe plus.");
      box.accounts = box.accounts.filter((a) => a.id !== id);
      if (box.active === id) box.active = box.accounts[0]?.id ?? null;
      commitAccounts();
    },
    authSkinHead: async () => null,
    skinHeadByName: async () => null,

    onAuthState: (cb) => sub(listeners.auth, cb),
    onAccountsState: (cb) => sub(listeners.accounts, cb),
  };
}
