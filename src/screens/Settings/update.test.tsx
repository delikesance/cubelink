import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Shell } from "../../app/shell";
import { createFakeServices } from "../../services/fake";

beforeEach(() => { window.location.hash = "#/settings"; });
afterEach(() => { cleanup(); vi.restoreAllMocks(); });

const open = () => fireEvent.click(screen.getByRole("tab", { name: "À propos" }));

describe("section Mise à jour", () => {
  it("affiche la version, vérifie puis indique que Cubelink est à jour", async () => {
    render(<Shell services={createFakeServices({ tickMs: 0 })} />);
    open();
    expect(await screen.findByText(/Version installée\s*:\s*0\.1\.0/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Chercher une mise à jour" }));
    expect(await screen.findByText("Cubelink est à jour. Vérifié à l'instant.")).toBeTruthy();
  });

  it("sans contrôle abouti : « aucune vérification » ; après un contrôle de fond : à jour, daté", async () => {
    const fake = createFakeServices({ tickMs: 0 });
    render(<Shell services={fake} />);
    open();
    await screen.findByText(/Version installée\s*:\s*0\.1\.0/);
    expect(screen.getByText("Aucune vérification effectuée pour l'instant.")).toBeTruthy();
    act(() => fake.emitUpdateState({ phase: "up_to_date", last_checked: Math.floor(Date.now() / 1000) - 2 * 3600 - 10 }));
    expect(screen.getByText("Cubelink est à jour. Vérifié il y a 2 h.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Chercher une mise à jour" })).toBeTruthy();
  });

  it("Microsoft Store : le Store livre les mises à jour, rien à chercher", async () => {
    const fake = createFakeServices({ tickMs: 0 });
    render(<Shell services={fake} />);
    open();
    await screen.findByText(/Version installée\s*:\s*0\.1\.0/);
    act(() => fake.emitUpdateState({ phase: "managed_by_store" }));
    expect(screen.getByText("Les mises à jour passent par le Microsoft Store.")).toBeTruthy();
    expect(screen.queryByText(/est à jour/)).toBeNull();
    expect(screen.queryByRole("button", { name: "Chercher une mise à jour" })).toBeNull();
  });

  it("téléchargement : progression et bouton désactivé, puis prête et installation", async () => {
    const fake = createFakeServices({ tickMs: 0 });
    render(<Shell services={fake} />);
    open();
    await screen.findByText(/Version installée\s*:\s*0\.1\.0/);
    act(() => fake.emitUpdateState({ phase: "downloading", version: "0.2.0", downloaded: 50, total: 100 }));
    expect(screen.getByText("Téléchargement de la version 0.2.0…")).toBeTruthy();
    expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("50");
    expect(screen.queryByRole("button", { name: "Chercher une mise à jour" })).toBeNull();
    act(() => fake.emitUpdateState({ phase: "ready" }));
    expect(screen.getByText("Version 0.2.0 prête à installer.")).toBeTruthy();
    // Version prête : un seul bouton, celui qui installe.
    expect(screen.queryByRole("button", { name: "Chercher une mise à jour" })).toBeNull();
    const spy = vi.spyOn(fake, "updateInstall");
    fireEvent.click(screen.getAllByRole("button", { name: "Redémarrer et installer" })[0]);
    expect(spy).toHaveBeenCalled();
  });

  it("version trouvée : rien n'est téléchargé sans accord, « Télécharger » le lance", async () => {
    const fake = createFakeServices({ tickMs: 0 });
    render(<Shell services={fake} />);
    open();
    await screen.findByText(/Version installée\s*:\s*0\.1\.0/);
    const spy = vi.spyOn(fake, "updateDownload");
    act(() => fake.emitUpdateState({ phase: "available", version: "0.2.0" }));
    expect(screen.getByText("Nouvelle version 0.2.0 disponible.")).toBeTruthy();
    expect(screen.queryByRole("progressbar")).toBeNull();
    expect(spy).not.toHaveBeenCalled();
    fireEvent.click(screen.getAllByRole("button", { name: "Télécharger la mise à jour" })[0]);
    expect(spy).toHaveBeenCalledTimes(1);
  });

  it("paquet Nix : version disponible, pas d'installation, bouton vers la release", async () => {
    const fake = createFakeServices({ tickMs: 0 });
    render(<Shell services={fake} />);
    open();
    await screen.findByText(/Version installée\s*:\s*0\.1\.0/);
    act(() => fake.emitUpdateState({ phase: "available_manual", version: "0.2.0", message: "Cubelink est installé via Nix : mets à jour ton paquet ou ton flake.", url: "https://github.com/delikesance/cubelink/releases/latest" }));
    expect(screen.getByText(/Nouvelle version 0\.2\.0 disponible\..*Nix/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Voir la release" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Redémarrer et installer" })).toBeNull();
  });

  it("affiche l'erreur", async () => {
    const fake = createFakeServices({ tickMs: 0 });
    render(<Shell services={fake} />);
    open();
    await screen.findByText(/Version installée\s*:\s*0\.1\.0/);
    act(() => fake.emitUpdateState({ phase: "error", message: "Serveur injoignable." }));
    expect(screen.getByText("Serveur injoignable.")).toBeTruthy();
  });
});

describe("bannière de mise à jour", () => {
  it("version disponible : propose le téléchargement sans le lancer ; « Plus tard » la masque", async () => {
    const fake = createFakeServices({ tickMs: 0 });
    render(<Shell services={fake} />);
    await waitFor(() => expect(screen.getByRole("main")).toBeTruthy());
    expect(screen.queryByRole("region", { name: "Mise à jour" })).toBeNull();
    const spy = vi.spyOn(fake, "updateDownload");
    act(() => fake.emitUpdateState({ phase: "available", version: "0.2.0" }));
    const banner = screen.getByRole("region", { name: "Mise à jour" });
    expect(banner.textContent).toMatch(/0\.2\.0 disponible/);
    expect(spy).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Télécharger" }));
    expect(spy).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: "Plus tard" }));
    expect(screen.queryByRole("region", { name: "Mise à jour" })).toBeNull();
  });
  it("téléchargement en échec : la bannière reste, avec la raison, et permet de réessayer", async () => {
    const fake = createFakeServices({ tickMs: 0 });
    render(<Shell services={fake} />);
    await waitFor(() => expect(screen.getByRole("main")).toBeTruthy());
    act(() => fake.emitUpdateState({ phase: "available", version: "0.2.0", message: "Impossible de joindre le serveur de mises à jour." }));
    expect(screen.getByRole("region", { name: "Mise à jour" }).textContent).toMatch(/Impossible de joindre/);
    expect(screen.getByRole("button", { name: "Télécharger" })).toBeTruthy();
  });
  it("pendant le téléchargement : progression ; une fois prête : installe au clic, fermable", async () => {
    const fake = createFakeServices({ tickMs: 0 });
    render(<Shell services={fake} />);
    await waitFor(() => expect(screen.getByRole("main")).toBeTruthy());
    act(() => fake.emitUpdateState({ phase: "downloading", version: "0.2.0", downloaded: 25, total: 100 }));
    expect(screen.getByRole("region", { name: "Mise à jour" }).textContent).toMatch(/Téléchargement… 25 %/);
    expect(screen.queryByRole("button", { name: "Redémarrer et installer" })).toBeNull();
    act(() => fake.emitUpdateState({ phase: "ready" }));
    expect(screen.getByRole("region", { name: "Mise à jour" }).textContent).toMatch(/0\.2\.0 prête/);
    const spy = vi.spyOn(fake, "updateInstall");
    fireEvent.click(screen.getByRole("button", { name: "Redémarrer et installer" }));
    expect(spy).toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Plus tard" }));
    expect(screen.queryByRole("region", { name: "Mise à jour" })).toBeNull();
  });
  it("serveur de groupe actif : la bannière prévient de l'arrêt propre, grise le bouton puis affiche le refus", async () => {
    const fake = createFakeServices({ tickMs: 0 });
    render(<Shell services={fake} />);
    await waitFor(() => expect(screen.getByRole("main")).toBeTruthy());
    act(() => fake.emitUpdateState({ phase: "ready", version: "0.2.0" }));
    const banner = () => screen.getByRole("region", { name: "Mise à jour" });
    expect(banner().textContent).toMatch(/Redémarre Cubelink pour l'installer/);
    expect(banner().textContent).not.toMatch(/serveur/i);
    act(() => { fake.seedHearth({ id: "g1", name: "Les copains", state: "hosting" }); });
    await waitFor(() => expect(banner().textContent).toMatch(/serveur de ton groupe sera arrêté proprement/));
    vi.spyOn(fake, "updateInstall").mockRejectedValueOnce("Un téléchargement de monde est en cours : attends sa fin.");
    const btn = screen.getByRole("button", { name: "Redémarrer et installer" });
    fireEvent.click(btn);
    expect(btn.getAttribute("aria-busy")).toBe("true");
    expect(banner().textContent).toMatch(/Arrêt du serveur de groupe/);
    await waitFor(() => expect(banner().textContent).toMatch(/Un téléchargement de monde est en cours/));
    expect(btn.getAttribute("aria-busy")).toBeNull();
  });
});
