import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { ShellContext, type ShellContextValue } from "../../app/context";
import { createFakeServices } from "../../services/fake";
import type { Instance, LaunchState, Services } from "../../services";
import InstancePage from "./index";
import { AERO, setup, ready, tab, openMenu } from "./instanceRender";

afterEach(cleanup);

describe("Page modpack", () => {
  it("affiche le nom, la ligne de méta et les 5 onglets (Aperçu actif)", async () => {
    setup();
    await ready();
    expect(screen.getByText(/Minecraft 1\.21\.1 · NeoForge .* · \d+ mods?/)).toBeTruthy();
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual(["Aperçu", "Mods", "Packs & shaders", "Réglages", "Logs"]);
    expect(tab("Aperçu").getAttribute("aria-selected")).toBe("true");
    expect(screen.getByRole("button", { name: "Jouer" })).toBeTruthy();
  });

  it("id inconnu : message et retour à l'accueil", async () => {
    const { navigate } = setup({}, { id: "inconnu" });
    expect(await screen.findByRole("heading", { level: 1, name: "Modpack introuvable" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Retour à l'accueil" }));
    expect(navigate).toHaveBeenCalledWith("main");
  });

  it("fix=1 : onglet Mods et recherche des correctifs lancée", async () => {
    const modsFixPlan = vi.fn(async () => ({ plan_id: "p", actions: [], unresolved: [] }));
    setup({ modsFixPlan }, { id: "inst-aeronautics", tab: "mods", fix: "1" });
    await ready();
    expect(await screen.findByRole("dialog", { name: "Corrections proposées" })).toBeTruthy();
    // L'appel part d'un effet : il peut suivre le rendu de la fenêtre d'un instant sous charge.
    await waitFor(() => expect(modsFixPlan).toHaveBeenCalledTimes(1));
  });

  it("lit l'onglet initial dans l'URL", async () => {
    setup({}, { id: "inst-aeronautics", tab: "mods" });
    await ready();
    expect(tab("Mods").getAttribute("aria-selected")).toBe("true");
    expect(await screen.findByRole("list", { name: "Mods installés" })).toBeTruthy();
  });

  it("onglets : clic, flèches, Début et Fin (tabindex itinérant)", async () => {
    setup();
    await ready();
    fireEvent.click(tab("Mods"));
    expect(tab("Mods").getAttribute("aria-selected")).toBe("true");
    expect(tab("Aperçu").getAttribute("tabindex")).toBe("-1");
    fireEvent.keyDown(tab("Mods"), { key: "ArrowRight" });
    expect(tab("Packs & shaders").getAttribute("aria-selected")).toBe("true");
    fireEvent.keyDown(tab("Packs & shaders"), { key: "ArrowRight" });
    expect(tab("Réglages").getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(tab("Réglages"));
    fireEvent.keyDown(tab("Réglages"), { key: "End" });
    expect(tab("Logs").getAttribute("aria-selected")).toBe("true");
    fireEvent.keyDown(tab("Logs"), { key: "ArrowRight" });
    expect(tab("Aperçu").getAttribute("aria-selected")).toBe("true");
    fireEvent.keyDown(tab("Aperçu"), { key: "ArrowLeft" });
    expect(tab("Logs").getAttribute("aria-selected")).toBe("true");
    fireEvent.keyDown(tab("Logs"), { key: "Home" });
    expect(tab("Aperçu").getAttribute("aria-selected")).toBe("true");
    expect(screen.getByRole("tabpanel").getAttribute("aria-labelledby")).toBe(tab("Aperçu").id);
  });
});

describe("Page modpack : packs et shaders", () => {
  it("l'onglet ouvre le catalogue des shaders pour ce modpack", async () => {
    const { navigate } = setup();
    await ready();
    fireEvent.click(tab("Packs & shaders"));
    const shaders = await screen.findByRole("region", { name: "Shaders" });
    fireEvent.click(within(shaders).getByRole("button", { name: "Parcourir" }));
    expect(navigate).toHaveBeenCalledWith("browse", { kind: "shader", instance: "inst-aeronautics" });
  });
});

describe("Page modpack : lancement", () => {
  it("Jouer lance l'instance, puis Annuler, Arrêter, chronomètre et échec avec Voir les logs", async () => {
    let emit: (s: LaunchState) => void = () => {};
    const launch = vi.fn(async () => {});
    const kill = vi.fn(async () => {});
    setup({ instancesLaunch: launch, instancesKill: kill, onLaunchState: (cb) => { emit = cb; return () => {}; } });
    fireEvent.click(await screen.findByRole("button", { name: "Jouer" }));
    await waitFor(() => expect(launch).toHaveBeenCalledWith("inst-aeronautics"));
    expect(screen.getByText("Préparation du jeu…")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Annuler le lancement" }));
    expect(kill).toHaveBeenCalledWith("inst-aeronautics");
    act(() => emit({ id: "inst-aeronautics", state: "running" }));
    expect(screen.getByText("En jeu")).toBeTruthy();
    expect(screen.getByText(/session/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Arrêter" }));
    expect(kill).toHaveBeenCalledTimes(2);
    act(() => emit({ id: "inst-aeronautics", state: "failed", message: "Java introuvable" }));
    const alert = screen.getByRole("alert");
    expect(alert.textContent).toContain("Échec du lancement");
    expect(alert.textContent).toContain("Java introuvable");
    fireEvent.click(within(alert).getByRole("button", { name: "Voir les logs" }));
    expect(tab("Logs").getAttribute("aria-selected")).toBe("true");
  });

  it("l'échec de l'appel de lancement est annoncé", async () => {
    setup({ instancesLaunch: async () => { throw new Error("introuvable : pack"); } });
    fireEvent.click(await screen.findByRole("button", { name: "Jouer" }));
    expect((await screen.findByRole("alert")).textContent).toContain("Échec du lancement");
  });
});

describe("Page modpack : échec de lancement d'un autre modpack", () => {
  it("l'échec de l'appel pour A n'apparaît pas sur la page de B, mais reste sur celle de A", async () => {
    const services = { ...createFakeServices({ tickMs: 0, requestCount: 0 }), modsCheck: async () => ({ issues: [], checked: 0 }), instancesLaunch: async () => { throw new Error("introuvable : Java"); } } as unknown as Services;
    const view = (id: string) => (
      <ShellContext.Provider value={{ services, route: "instance", params: { id }, navigate: vi.fn(), setTitle: () => {}, goBack: () => {}, canGoBack: true } as ShellContextValue}>
        <InstancePage key={id} />
      </ShellContext.Provider>
    );
    const { rerender } = render(view("inst-aeronautics"));
    fireEvent.click(await screen.findByRole("button", { name: "Jouer" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("Java");

    rerender(view("inst-atm10"));
    expect(await screen.findByRole("heading", { level: 1, name: "All the Mods 10" })).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByText(/Échec du lancement/)).toBeNull();

    rerender(view("inst-aeronautics"));
    expect((await screen.findByRole("alert")).textContent).toContain("Java");
  });
});

describe("Page modpack : amis sur ce pack", () => {
  it("liste les parties en cours sur ce pack et rejoint l'ami", async () => {
    const { services, navigate } = setup();
    await ready();
    expect(screen.getByText(/Personne n'y joue/)).toBeTruthy();
    const friend = (await services.friendList())[0].friend;
    act(() => { services.emitInvite({ public_key: friend.public_key, pack: AERO, world_name: "Monde test" }); });
    fireEvent.click(await screen.findByRole("button", { name: `Rejoindre ${friend.name}` }));
    expect(navigate).toHaveBeenCalledWith("join", { friend: friend.public_key });
  });

  it("ignore les parties d'un autre pack", async () => {
    const { services } = setup();
    await ready();
    const friend = (await services.friendList())[0].friend;
    act(() => { services.emitInvite({ public_key: friend.public_key, pack: "Autre pack" }); });
    await waitFor(() => expect(screen.getByText(/Personne n'y joue/)).toBeTruthy());
  });
});

describe("Page modpack : menu ⋯", () => {
  it("propose les 6 actions, Parcourir des mods navigue, Ouvrir le dossier appelle le service", async () => {
    const open = vi.fn(async () => {});
    const { navigate } = setup({ instancesOpenFolder: open });
    const menu = await openMenu();
    expect(within(menu).getAllByRole("menuitem").map((i) => i.textContent)).toEqual([
      "Choisir une illustration", "Définir l'icône", "Chercher automatiquement", "Parcourir des mods", "Ouvrir le dossier", "Supprimer",
    ]);
    fireEvent.click(within(menu).getByRole("menuitem", { name: "Parcourir des mods" }));
    expect(navigate).toHaveBeenCalledWith("browse", { kind: "mod", instance: "inst-aeronautics" });
    fireEvent.click(screen.getByRole("button", { name: `Actions de ${AERO}` }));
    fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "Ouvrir le dossier" }));
    expect(open).toHaveBeenCalledWith("inst-aeronautics");
  });

  it("Échap ferme le menu et rend le focus au bouton", async () => {
    setup();
    await openMenu();
    fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(screen.getByRole("button", { name: `Actions de ${AERO}` }));
  });

  it("Définir l'icône : pickFiles puis instancesArtSet icon ; annulation sans appel", async () => {
    const withArt = (): Instance => ({
      id: "inst-aeronautics", name: AERO, minecraft: "1.21.1", loader: { loader: "neoforge", version: "21.1.1" }, ram_mb: 8192, mod_count: 94, java_path: null, jvm_args: "", wrapper: "",
      art: { source: "custom", project_id: "p", title: "t", author: "a", summary: "", color: null, icon: "icon.png", screenshots: [], page_url: null },
    });
    const set = vi.fn(async () => withArt());
    const pick = vi.fn(async () => [] as string[]);
    setup({ instancesArtSet: set, pickFiles: pick });
    fireEvent.click(within(await openMenu()).getByRole("menuitem", { name: "Définir l'icône" }));
    await waitFor(() => expect(pick).toHaveBeenCalled());
    expect(set).not.toHaveBeenCalled();
    pick.mockResolvedValueOnce(["C:\\img\\icon.png"]);
    fireEvent.click(screen.getByRole("button", { name: `Actions de ${AERO}` }));
    fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "Définir l'icône" }));
    await waitFor(() => expect(set).toHaveBeenCalledWith("inst-aeronautics", "C:\\img\\icon.png", "icon"));
    expect(await screen.findByText("Icône définie.")).toBeTruthy();
  });

  it("Chercher automatiquement : l'erreur est annoncée", async () => {
    setup();
    fireEvent.click(within(await openMenu()).getByRole("menuitem", { name: "Chercher automatiquement" }));
    expect((await screen.findByRole("alert")).textContent).toMatch(/Aucun modpack correspondant/);
  });
});

describe("Page modpack : suppression", () => {
  it("confirmation (alertdialog) : Annuler ne supprime rien", async () => {
    const del = vi.fn(async () => {});
    const { navigate } = setup({ instancesDelete: del });
    fireEvent.click(within(await openMenu()).getByRole("menuitem", { name: "Supprimer" }));
    const dlg = await screen.findByRole("alertdialog");
    fireEvent.click(within(dlg).getByRole("button", { name: "Annuler" }));
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(del).not.toHaveBeenCalled();
    expect(navigate).not.toHaveBeenCalled();
  });

  it("Supprimer confirmé : instancesDelete puis navigate(main)", async () => {
    const del = vi.fn(async () => {});
    const { navigate } = setup({ instancesDelete: del });
    fireEvent.click(within(await openMenu()).getByRole("menuitem", { name: "Supprimer" }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Supprimer" }));
    await waitFor(() => expect(navigate).toHaveBeenCalledWith("main"));
    expect(del).toHaveBeenCalledWith("inst-aeronautics");
  });

  it("échec de la suppression : erreur affichée, pas de navigation", async () => {
    const { navigate } = setup({ instancesDelete: async () => { throw new Error("fichier verrouillé"); } });
    fireEvent.click(within(await openMenu()).getByRole("menuitem", { name: "Supprimer" }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Supprimer" }));
    expect((await screen.findByRole("alert")).textContent).toContain("fichier verrouillé");
    expect(navigate).not.toHaveBeenCalled();
  });
});
