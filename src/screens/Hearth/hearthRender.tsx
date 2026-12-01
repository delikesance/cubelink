// Montage des écrans Hearth pour les tests : contexte du shell, accueil, page d'un serveur.
import { vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import { ShellContext, type ShellContextValue } from "../../app/context";
import { createFakeServices } from "../../services/fake";
import { HearthSection } from "./HearthSection";
import Hearth from "./index";

export function shell(services: ReturnType<typeof createFakeServices>, params: Record<string, string>) {
  const navigate = vi.fn();
  const goBack = vi.fn();
  const value = { services, route: "hearth", params, navigate, goBack, canGoBack: false, setTitle: () => {} } as ShellContextValue;
  return { navigate, goBack, value };
}

export function home(g?: Parameters<ReturnType<typeof createFakeServices>["seedHearth"]>[0], detail?: Parameters<ReturnType<typeof createFakeServices>["seedHearth"]>[1]) {
  const services = createFakeServices({ tickMs: 0 });
  if (g) services.seedHearth(g, detail);
  const navigate = vi.fn();
  render(<HearthSection services={services} navigate={navigate} />);
  return { services, navigate };
}

export function page(params: Record<string, string>, seed?: Parameters<ReturnType<typeof createFakeServices>["seedHearth"]>[0], detail?: Parameters<ReturnType<typeof createFakeServices>["seedHearth"]>[1]) {
  const services = createFakeServices({ tickMs: 0 });
  if (seed) services.seedHearth(seed, detail);
  const s = shell(services, params);
  render(<ShellContext.Provider value={s.value}><Hearth /></ShellContext.Provider>);
  return { services, ...s };
}

export async function withBlocker() {
  const services = createFakeServices({ tickMs: 0 });
  const noor = (await services.friendList()).find((f) => f.friend.name === "Noor")!.friend.public_key;
  services.seedHearth({ id: "g1", name: "Les copains" }, {
    blocker: { member: { public_key: noor, name: "Noor", online: false }, days: 9 },
    members: [
      { public_key: "me", name: "Moi", online: true, is_me: true, is_creator: true, sync: "ok", version: 2, unseen_days: null },
      { public_key: noor, name: "Noor", online: false, is_me: false, is_creator: false, sync: "ok", version: 3, unseen_days: 9 },
    ],
  });
  const s = shell(services, { id: "g1" });
  render(<ShellContext.Provider value={s.value}><Hearth /></ShellContext.Provider>);
  return { services, pk: noor };
}

export const me = { public_key: "me", name: "Toi", online: true, is_me: true, is_creator: true, sync: "ok", version: 1, unseen_days: null } as const;
export const noor = { public_key: "noor", name: "Noor", online: false, is_me: false, is_creator: false, sync: "ok", version: 1, unseen_days: null } as const;

/** Groupe à deux membres, ouvert sur sa page ; `leave` remplace hearthLeave. */
export function twoMembers(id: string, leave?: () => Promise<void>) {
  const services = createFakeServices({ tickMs: 0 });
  services.seedHearth({ id, name: "Les copains" }, { members: [{ ...me }, { ...noor }] });
  if (leave) services.hearthLeave = async (gid) => { services.hearthCalls.push({ kind: "Leave", args: [gid] }); await leave(); };
  const s = shell(services, { id });
  render(<ShellContext.Provider value={s.value}><Hearth /></ShellContext.Provider>);
  return { services, s };
}
export const clickQuitter = async () => {
  // sur ma ligne de l'onglet Membres, sans changer d'onglet
  fireEvent.click(await screen.findByRole("button", { name: "Quitter" }));
  return await screen.findByRole("alertdialog");
};

