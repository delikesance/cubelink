import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { createFakeServices, FAKE_MANIFEST_HASH } from "../../services/fake";
import { setup, startJoin } from "./joinRender";

afterEach(cleanup);

describe("Join", () => {
  it("avertit du disque et du compte hors ligne sans bloquer « Rejoindre et jouer »", async () => {
    const accounts = [{ id: "off-notch", kind: "offline" as const, name: "Notch", uuid: "u" }];
    const { navigate } = setup(createFakeServices({ tickMs: 0, accounts, freeDiskBytes: 500_000_000 }));
    await screen.findByText("mods/mod-maison.jar");
    const box = screen.getByTestId("join-warnings");
    expect(box.getAttribute("role")).toBe("status");
    expect(screen.getByTestId("warn-disk").textContent).toMatch(/Il te faut 1,1 Go libres, il en reste 500 Mo/);
    expect(screen.getByTestId("warn-offline").textContent).toMatch(/compte hors ligne/);
    fireEvent.click(screen.getByRole("checkbox", { name: /confiance/ }));
    expect((screen.getByRole("button", { name: "Rejoindre et jouer" }) as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "Changer de compte" }));
    expect(navigate).toHaveBeenCalledWith("settings", { tab: "compte" });
  });

  it("arrondit le besoin au-dessus et l'espace libre au-dessous (jamais « 2 Go libres, il en reste 2 Go »)", async () => {
    // Libre juste sous le besoin (reçu + 1 Gio) : les deux tailles doivent différer à l'affichage.
    setup(createFakeServices({ tickMs: 0, freeDiskBytes: 1_073_741_900 }));
    await screen.findByText("mods/mod-maison.jar");
    const txt = screen.getByTestId("warn-disk").textContent ?? "";
    const [, need, free] = txt.match(/Il te faut ([\d,]+) Go libres, il en reste ([\d,]+) Go/) ?? [];
    expect(Number(need.replace(",", "."))).toBeGreaterThan(Number(free.replace(",", ".")));
  });

  it("aucun bloc d'avertissement sans disque trop juste ni compte hors ligne", async () => {
    setup(createFakeServices({ tickMs: 0, freeDiskBytes: 50_000_000_000 }));
    await screen.findByText("mods/mod-maison.jar");
    expect(screen.queryByTestId("join-warnings")).toBeNull();
  });

  it("RAM : valeur des paramètres par défaut, ou valeur choisie transmise à joinStart", async () => {
    const start = vi.fn(async () => {});
    setup({ joinStart: start });
    await screen.findByText("mods/mod-maison.jar");
    const inherit = screen.getByRole("checkbox", { name: /Valeur des paramètres/ }) as HTMLInputElement;
    expect(inherit.checked).toBe(true);
    fireEvent.click(inherit);
    fireEvent.change(screen.getByRole("slider", { name: "Mémoire allouée (Go)" }), { target: { value: "10" } });
    await startJoin();
    expect(start).toHaveBeenCalledWith("pk-alex", FAKE_MANIFEST_HASH, true, 10240);
  });

  it("affiche le plan sans rien télécharger, titre focalisé", async () => {
    const start = vi.fn(async () => {});
    setup({ joinStart: start });
    await screen.findByRole("button", { name: "Rejoindre et jouer" });
    await waitFor(() => expect(document.activeElement?.tagName).toBe("H1"));
    expect(screen.getByRole("heading", { level: 1 }).textContent).toMatch(/^Rejoindre /);
    expect(screen.getByText(/Minecraft \d/)).toBeTruthy();
    expect(screen.getByText(/Java \d+/)).toBeTruthy();
    expect(document.querySelector(".join-body")?.textContent).toContain("à recevoir");
    expect(screen.getByText(/Liste des fichiers \(/)).toBeTruthy();
    expect(start).not.toHaveBeenCalled();
  });

  it("signale les mods inconnus et exige la confiance", async () => {
    setup();
    expect(await screen.findByText("mods/mod-maison.jar")).toBeTruthy();
    expect(screen.getByText(/L'intégrité est vérifiée, pas la sécurité/)).toBeTruthy();
    const btn = screen.getByRole("button", { name: "Rejoindre et jouer" }) as HTMLButtonElement;
    expect(btn.disabled).toBe(true);
    fireEvent.click(screen.getByRole("checkbox", { name: /confiance/ }));
    expect(btn.disabled).toBe(false);
  });

  it("mods inconnus : avertissement et case de confiance dans la carte, avant les versions et le bouton", async () => {
    setup();
    await screen.findByText("mods/mod-maison.jar");
    const card = document.querySelector(".join-card") as HTMLElement;
    const warn = card.querySelector(".join-warn") as HTMLElement;
    const body = card.querySelector(".join-body") as HTMLElement;
    const trust = screen.getByRole("checkbox", { name: /confiance/ });
    const btn = screen.getByRole("button", { name: "Rejoindre et jouer" });
    const before = (a: Node, b: Node) => !!(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);
    expect(card.contains(warn)).toBe(true);
    expect(card.contains(trust)).toBe(true);
    // Avertissement après le titre, avant les versions et le résumé ; case avant le bouton.
    expect(before(card.querySelector(".join-who")!, warn)).toBe(true);
    expect(before(warn, body)).toBe(true);
    // La case est dans l'avertissement qu'elle accepte, donc visible avec la liste, et avant le bouton qu'elle débloque.
    expect(warn.contains(trust)).toBe(true);
    expect(before(trust, btn)).toBe(true);
  });

  it("échec de joinStart : erreur sur le plan, pas de transfert", async () => {
    setup({ joinStart: vi.fn().mockRejectedValue(new Error("Ton ami est hors ligne.")) });
    await screen.findByText("mods/mod-maison.jar");
    fireEvent.click(screen.getByRole("checkbox", { name: /confiance/ }));
    fireEvent.click(screen.getByRole("button", { name: "Rejoindre et jouer" }));
    expect(await screen.findByText(/est hors ligne\./)).toBeTruthy();
    expect(screen.queryByRole("progressbar")).toBeNull();
  });

  it("sans mod inconnu, Rejoindre est actif directement", async () => {
    const base = createFakeServices({ tickMs: 0 });
    setup({ joinPlan: async () => ({ ...(await base.joinPlan("x")), unknown_mods: [] }) });
    await screen.findByRole("button", { name: "Rejoindre et jouer" });
    expect((screen.getByRole("button", { name: "Rejoindre et jouer" }) as HTMLButtonElement).disabled).toBe(false);
    expect(screen.queryByRole("checkbox", { name: /confiance/ })).toBeNull();
  });

  it("mod inconnu déjà accepté : pas de case de confiance, simple mention", async () => {
    const base = createFakeServices({ tickMs: 0 });
    setup({ joinPlan: async () => ({ ...(await base.joinPlan("x")), unknown_mods: [], unknown_trusted: ["mods/mod-maison.jar"] }) });
    await screen.findByRole("button", { name: "Rejoindre et jouer" });
    expect((screen.getByRole("button", { name: "Rejoindre et jouer" }) as HTMLButtonElement).disabled).toBe(false);
    expect(screen.queryByRole("checkbox", { name: /confiance/ })).toBeNull();
    expect(screen.getByTestId("already-trusted").textContent).toMatch(/déjà été accepté/);
  });

  it("ami de confiance : pas de case pour ses jars, note friend-trusted et acceptUnknown=false", async () => {
    const base = createFakeServices({ tickMs: 0 });
    const noor = (await base.friendList()).find((f) => f.friend.trust === "always")!;
    const start = vi.fn(base.joinStart);
    setup({ ...base, joinStart: start }, { friend: noor.friend.public_key });
    const btn = (await screen.findByRole("button", { name: "Rejoindre et jouer" })) as HTMLButtonElement;
    expect(btn.disabled).toBe(false);
    expect(screen.queryByRole("checkbox", { name: /confiance/ })).toBeNull();
    expect(screen.getByTestId("friend-trusted").textContent).toContain(noor.friend.name);
    fireEvent.click(btn);
    await waitFor(() => expect(start).toHaveBeenCalledWith(noor.friend.public_key, FAKE_MANIFEST_HASH, false, 0));
  });

  it("ami de confiance avec script KubeJS : la case reste exigée pour le script et friend-trusted est affiché", async () => {
    const base = createFakeServices({ tickMs: 0 });
    const noor = (await base.friendList()).find((f) => f.friend.trust === "always")!;
    setup({
      ...base,
      joinPlan: async (pk) => ({
        ...(await base.joinPlan(pk)),
        unknown_scripts: ["kubejs/server_scripts/x.js"],
      }),
    }, { friend: noor.friend.public_key });
    expect(await screen.findByText("kubejs/server_scripts/x.js")).toBeTruthy();
    expect((screen.getByRole("button", { name: "Rejoindre et jouer" }) as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByTestId("friend-trusted").textContent).toContain(noor.friend.name);
  });

  it("Annuler et Échap reviennent en arrière (fallback main)", async () => {
    const { goBack } = setup();
    await screen.findByRole("button", { name: "Rejoindre et jouer" });
    fireEvent.click(screen.getByRole("button", { name: "Annuler" }));
    expect(goBack).toHaveBeenCalledWith("main");
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(goBack).toHaveBeenCalledTimes(2);
  });

  it("clé absente : message et retour", () => {
    const { goBack } = setup({}, {});
    expect(screen.getByRole("alert").textContent).toContain("Ami introuvable");
    fireEvent.click(screen.getByRole("button", { name: "Retour à l'accueil" }));
    expect(goBack).toHaveBeenCalledWith("main");
  });

  it("erreur puis Réessayer", async () => {
    const base = createFakeServices({ tickMs: 0 });
    const plan = vi.fn()
      .mockRejectedValueOnce(new Error("Ton ami est hors ligne."))
      .mockImplementation(() => base.joinPlan("x"));
    setup({ joinPlan: plan });
    expect(await screen.findByText("Ton ami est hors ligne.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Réessayer" }));
    expect(await screen.findByRole("button", { name: "Rejoindre et jouer" })).toBeTruthy();
    expect(plan).toHaveBeenCalledTimes(2);
  });

  /** S1 (T2) : un jar non vérifié (p. ex. sans sha1 dans le manifeste) exige la case de confiance, comme un inconnu. */
  it("jars non vérifiés : traités comme inconnus, la case de confiance est obligatoire", async () => {
    const base = createFakeServices({ tickMs: 0 });
    const start = vi.fn(async () => {});
    setup({ joinStart: start, joinPlan: async () => ({ ...(await base.joinPlan("x")), unknown_mods: [], unknown_unchecked: ["mods/x.jar"] }) });
    expect(await screen.findByText("mods/x.jar")).toBeTruthy();
    expect(screen.getByTestId("unchecked").textContent).toMatch(/traités comme inconnus/);
    const btn = screen.getByRole("button", { name: "Rejoindre et jouer" }) as HTMLButtonElement;
    expect(btn.disabled).toBe(true);
    fireEvent.click(screen.getByRole("checkbox", { name: /confiance/ }));
    fireEvent.click(btn);
    await waitFor(() => expect(start).toHaveBeenCalledWith("pk-alex", FAKE_MANIFEST_HASH, true, 0));
  });

  it("scripts KubeJS : la case de confiance est obligatoire", async () => {
    const base = createFakeServices({ tickMs: 0 });
    setup({ joinPlan: async () => ({ ...(await base.joinPlan("x")), unknown_mods: [], unknown_scripts: ["kubejs/server_scripts/a.js"] }) });
    expect(await screen.findByText("kubejs/server_scripts/a.js")).toBeTruthy();
    expect((screen.getByRole("button", { name: "Rejoindre et jouer" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("le monde a changé depuis le plan : message et nouveau plan à revérifier", async () => {
    const base = createFakeServices({ tickMs: 0 });
    const plan = vi.fn(() => base.joinPlan("x"));
    setup({ joinPlan: plan, joinStart: vi.fn().mockRejectedValue(new Error("La partie de ton ami a changé depuis l'affichage du plan : vérifie le nouveau plan avant de rejoindre.")) });
    await screen.findByText("mods/mod-maison.jar");
    fireEvent.click(screen.getByRole("checkbox", { name: /confiance/ }));
    fireEvent.click(screen.getByRole("button", { name: "Rejoindre et jouer" }));
    expect(await screen.findByText(/a changé depuis l'affichage du plan/)).toBeTruthy();
    await waitFor(() => expect(plan).toHaveBeenCalledTimes(2));
    await screen.findByText("mods/mod-maison.jar");
    expect((screen.getByRole("checkbox", { name: /confiance/ }) as HTMLInputElement).checked).toBe(false);
  });
});
