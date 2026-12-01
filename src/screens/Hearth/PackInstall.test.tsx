import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { ShellContext, type ShellContextValue } from "../../app/context";
import { createFakeServices, FAKE_MANIFEST_HASH } from "../../services/fake";
import { HearthSection } from "./HearthSection";
import Hearth from "./index";

afterEach(cleanup);

type Fake = ReturnType<typeof createFakeServices>;
const missing = { id: "g1", name: "Les copains", state: "pack_missing" as const, can_host: false, instance_id: null };

function page(params: Record<string, string>, seed: Parameters<Fake["seedHearth"]>[0], detail?: Parameters<Fake["seedHearth"]>[1]) {
  const services = createFakeServices({ tickMs: 0 });
  services.seedHearth(seed, detail);
  const navigate = vi.fn();
  const value = { services, route: "hearth", params, navigate, goBack: vi.fn(), canGoBack: false, setTitle: () => {} } as ShellContextValue;
  render(<ShellContext.Provider value={value}><Hearth /></ShellContext.Provider>);
  return { services, navigate };
}

describe("Installer le modpack du groupe", () => {
  it("la bannière ne propose pas une instance du mauvais loader", async () => {
    page({ id: "g1" }, { ...missing, minecraft: "1.20.1" });
    await screen.findByRole("button", { name: "Installer le modpack" });
    // Prominence II : 1.20.1 mais Fabric, le groupe est NeoForge.
    expect(screen.queryByRole("button", { name: /Utiliser Prominence II/ })).toBeNull();
    expect(screen.queryByRole("button", { name: /Utiliser Create: Aeronautics/ })).toBeNull();
  });

  it("la bannière garde les instances du bon loader et de la bonne version", async () => {
    page({ id: "g1" }, missing);
    expect(await screen.findByRole("button", { name: /Utiliser Create: Aeronautics/ })).toBeTruthy();
    expect(screen.getByText(/Installe-le depuis un membre en ligne/)).toBeTruthy();
  });

  it("parcours : plan, accord obligatoire, transfert, carte liée", async () => {
    const { services } = page({ id: "g1" }, missing);
    fireEvent.click(await screen.findByRole("button", { name: "Installer le modpack" }));
    await screen.findByText("Modpack de Alex");
    expect(screen.getByText(/3 fichiers à recevoir \(3 Mo\), 91 déjà sur ce PC/)).toBeTruthy();
    expect(screen.getByText("mods/mod-maison.jar")).toBeTruthy();
    const install = screen.getByRole("button", { name: "Installer" }) as HTMLButtonElement;
    expect(install.disabled).toBe(true);
    fireEvent.click(screen.getByRole("checkbox", { name: /Je fais confiance à Alex/ }));
    expect(install.disabled).toBe(false);
    fireEvent.click(install);
    await screen.findByText("Modpack installé : le serveur est prêt.");
    const alex = (await services.friendList())[0]!.friend.public_key;
    expect(services.hearthCalls).toEqual([{ kind: "PackInstall", args: ["g1", alex, FAKE_MANIFEST_HASH, true] }]);
    const card = (await services.hearthList()).find((c) => c.id === "g1")!;
    expect(card.state).toBe("idle");
    expect(card.instance_id).toBeTruthy();
    expect(card.can_host).toBe(true);
  });

  it("install=1 ouvre le panneau tout seul", async () => {
    page({ id: "g1", install: "1" }, missing);
    await screen.findByText("Modpack de Alex");
  });

  it("le bouton de la carte ouvre la page avec install=1", async () => {
    const services = createFakeServices({ tickMs: 0 });
    services.seedHearth(missing);
    const navigate = vi.fn();
    render(<HearthSection services={services} navigate={navigate} />);
    fireEvent.click(await screen.findByRole("button", { name: "Installer le modpack" }));
    expect(navigate).toHaveBeenCalledWith("hearth", { id: "g1", install: "1" });
  });

  it("aucun membre en ligne : message d'erreur et Réessayer", async () => {
    const me = { public_key: "9".repeat(64), name: "Moi", online: true, is_me: true, is_creator: true, sync: "ok" as const, version: 1, unseen_days: null };
    page({ id: "g1", install: "1" }, missing, { members: [me] });
    expect((await screen.findByRole("alert")).textContent).toMatch(/Aucun membre en ligne n'a le modpack du groupe/);
    expect(screen.getByRole("button", { name: "Réessayer" })).toBeTruthy();
  });
});
