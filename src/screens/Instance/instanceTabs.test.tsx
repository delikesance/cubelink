import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { createFakeServices } from "../../services/fake";
import type { LaunchLogEvent } from "../../services";
import { UNDO_MS } from "../Main/modsFormat";
import { isLinuxHost } from "../Main/SettingsDialog";
import { AERO, setup, ready, tab } from "./instanceRender";

afterEach(cleanup);

describe("Page modpack : onglet Mods", () => {
  async function openMods() {
    const view = setup({}, { id: "inst-aeronautics", tab: "mods" });
    await ready();
    const list = await screen.findByRole("list", { name: "Mods installés" });
    return { ...view, panel: screen.getByRole("tabpanel"), list };
  }

  it("liste les mods, sans bouton Fermer, et met à jour le compteur de l'en-tête", async () => {
    const { panel } = await openMods();
    expect(within(panel).getAllByRole("listitem")).toHaveLength(9);
    expect(within(panel).getByText("Personnalisé")).toBeTruthy();
    expect(within(panel).getByText(/9 mods · 8 activés/)).toBeTruthy();
    expect(within(panel).queryByRole("button", { name: "Fermer" })).toBeNull();
    expect(await screen.findByText(/· 9 mods$/)).toBeTruthy();
  });

  it("filtre par nom", async () => {
    const { panel } = await openMods();
    fireEvent.change(within(panel).getByRole("searchbox"), { target: { value: "sodium" } });
    expect(within(panel).getAllByRole("listitem")).toHaveLength(1);
    fireEvent.change(within(panel).getByRole("searchbox"), { target: { value: "zzz" } });
    expect(within(panel).getByText("Aucun mod ne correspond à la recherche.")).toBeTruthy();
  });

  it("l'interrupteur active/désactive le mod", async () => {
    const { panel, services } = await openMods();
    fireEvent.click(within(panel).getByRole("switch", { name: "Désactiver sodium-1.1.0.jar" }));
    await waitFor(() => expect(within(panel).getByRole("switch", { name: "Activer sodium-1.1.0.jar" }).getAttribute("aria-checked")).toBe("false"));
    expect((await services.modsList("inst-aeronautics")).find((m) => m.file === "sodium-1.1.0.jar")?.enabled).toBe(false);
  });

  it("suppression annulable : Annuler rétablit le mod, puis suppression appliquée après le délai", async () => {
    const { panel, services } = await openMods();
    const rm = vi.spyOn(services, "modsRemove");
    fireEvent.click(within(panel).getByRole("button", { name: "Supprimer mod-maison.jar" }));
    fireEvent.click(within(panel).getByRole("button", { name: /^Annuler \(\d+ s\)$/ }));
    expect(within(panel).getByText("mod-maison.jar")).toBeTruthy();
    expect(rm).not.toHaveBeenCalled();
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      fireEvent.click(within(panel).getByRole("button", { name: "Supprimer mod-maison.jar" }));
      await act(async () => { await vi.advanceTimersByTimeAsync(UNDO_MS + 50); });
    } finally { vi.useRealTimers(); }
    await waitFor(() => expect(within(panel).queryByText("mod-maison.jar")).toBeNull());
    expect(await services.modsList("inst-aeronautics")).toHaveLength(8);
  });

  it("ajoute des mods (bouton) et les .jar déposés, refuse les autres fichiers", async () => {
    const { panel, services } = await openMods();
    services.setPickedFiles(["C:\\x\\nouveau.jar"]);
    fireEvent.click(within(panel).getByRole("button", { name: "Ajouter un .jar" }));
    expect(await within(panel).findByText("nouveau.jar")).toBeTruthy();
    act(() => services.dropFiles(["/tmp/a.jar", "/tmp/notes.txt"]));
    expect(await within(panel).findByText("a.jar")).toBeTruthy();
    expect(within(panel).getByText(/refusé.*notes\.txt/)).toBeTruthy();
  });

  it("« Parcourir des mods » navigue vers browse avec l'instance", async () => {
    const { panel, navigate } = await openMods();
    fireEvent.click(within(panel).getByRole("button", { name: "Parcourir des mods" }));
    expect(navigate).toHaveBeenCalledWith("browse", { kind: "mod", instance: "inst-aeronautics" });
  });
});

describe("Page modpack : onglet Réglages", () => {
  it("enregistre nom, RAM, Java et JVM via instancesUpdate et reste sur la page", async () => {
    const update = vi.fn(async (id: string, patch: object) => ({
      id, name: "Renommé", minecraft: "1.21.1", loader: { loader: "neoforge" as const, version: "1" }, ram_mb: 8192, mod_count: 94, java_path: null, jvm_args: "", wrapper: "", art: null, ...patch,
    }));
    setup({ instancesUpdate: update });
    await ready();
    fireEvent.click(tab("Réglages"));
    const panel = screen.getByRole("tabpanel");
    expect(within(panel).queryByRole("button", { name: "Annuler" })).toBeNull();
    fireEvent.change(within(panel).getByLabelText("Nom de l'instance"), { target: { value: "Renommé" } });
    fireEvent.change(within(panel).getByLabelText("Mémoire allouée (Go)"), { target: { value: "8" } });
    fireEvent.change(within(panel).getByLabelText(/Chemin de Java/), { target: { value: "C:\\java\\bin\\java.exe" } });
    fireEvent.change(within(panel).getByLabelText("Arguments JVM"), { target: { value: "-XX:+UseG1GC" } });
    fireEvent.click(within(panel).getByRole("button", { name: "Enregistrer" }));
    await waitFor(() => expect(update).toHaveBeenCalledWith("inst-aeronautics", {
      name: "Renommé", ram_mb: 8192, java_path: "C:\\java\\bin\\java.exe", jvm_args: "-XX:+UseG1GC",
    }));
    expect(await screen.findByRole("heading", { level: 1, name: "Renommé" })).toBeTruthy();
    expect(await within(screen.getByRole("tabpanel")).findByText("Réglages enregistrés.")).toBeTruthy();
  });

  it("vider le chemin de Java envoie une chaîne vide (jamais null) et l'efface vraiment", async () => {
    const fake = createFakeServices({ tickMs: 0, requestCount: 0 });
    const update = vi.fn(fake.instancesUpdate);
    setup({ instancesUpdate: update });
    await ready();
    fireEvent.click(tab("Réglages"));
    const panel = screen.getByRole("tabpanel");
    fireEvent.change(within(panel).getByLabelText("Nom de l'instance"), { target: { value: "Aero" } });
    const java = within(panel).getByLabelText(/Chemin de Java/) as HTMLInputElement;
    fireEvent.change(java, { target: { value: "/usr/lib/jvm/java-17/bin/java" } });
    fireEvent.click(within(panel).getByRole("button", { name: "Enregistrer" }));
    await waitFor(() => expect(update).toHaveBeenCalledTimes(1));
    expect(update.mock.calls[0][1].java_path).toBe("/usr/lib/jvm/java-17/bin/java");
    await within(screen.getByRole("tabpanel")).findByText("Réglages enregistrés.");
    fireEvent.change(java, { target: { value: "   " } });
    fireEvent.click(within(screen.getByRole("tabpanel")).getByRole("button", { name: "Enregistrer" }));
    await waitFor(() => expect(update).toHaveBeenCalledTimes(2));
    expect(update.mock.calls[1][1].java_path).toBe("");
    expect(await update.mock.results[1].value).toMatchObject({ java_path: null });
  });

  it("Linux : la commande d'enrobage s'enregistre avec les autres réglages (absente ailleurs)", async () => {
    expect(isLinuxHost("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15")).toBe(true);
    expect(isLinuxHost("Mozilla/5.0 (Windows NT 10.0; Win64; x64)")).toBe(false);
    expect(isLinuxHost("Mozilla/5.0 (Linux; Android 14)")).toBe(false);
    expect(screen.queryByLabelText(/Commande d'enrobage/)).toBeNull();
    const ua = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15");
    try {
      const update = vi.fn(async (id: string, patch: object) => ({
        id, name: AERO, minecraft: "1.21.1", loader: { loader: "neoforge" as const, version: "1" }, ram_mb: 8192, mod_count: 94, java_path: null, jvm_args: "", wrapper: "", art: null, ...patch,
      }));
      setup({ instancesUpdate: update });
      await ready();
      fireEvent.click(tab("Réglages"));
      const panel = screen.getByRole("tabpanel");
      fireEvent.change(within(panel).getByLabelText("Nom de l'instance"), { target: { value: "Aero" } });
      fireEvent.change(within(panel).getByLabelText(/Commande d'enrobage/), { target: { value: "  gamemoderun mangohud " } });
      fireEvent.click(within(panel).getByRole("button", { name: "Enregistrer" }));
      await waitFor(() => expect(update).toHaveBeenCalledWith("inst-aeronautics", expect.objectContaining({ wrapper: "gamemoderun mangohud" })));
    } finally {
      ua.mockRestore();
    }
  });

  it("valide le nom et affiche l'erreur du service", async () => {
    const update = vi.fn(async () => { throw new Error("disque plein"); });
    setup({ instancesUpdate: update });
    await ready();
    fireEvent.click(tab("Réglages"));
    const panel = screen.getByRole("tabpanel");
    fireEvent.change(within(panel).getByLabelText("Nom de l'instance"), { target: { value: "" } });
    fireEvent.click(within(panel).getByRole("button", { name: "Enregistrer" }));
    expect(update).not.toHaveBeenCalled();
    fireEvent.change(within(panel).getByLabelText("Nom de l'instance"), { target: { value: "Valide" } });
    fireEvent.click(within(panel).getByRole("button", { name: "Enregistrer" }));
    expect((await within(panel).findByText("disque plein"))).toBeTruthy();
  });

  it("zone dangereuse : confirmation intégrée puis suppression et retour à l'accueil", async () => {
    const del = vi.fn(async () => {});
    const { navigate } = setup({ instancesDelete: del });
    await ready();
    fireEvent.click(tab("Réglages"));
    const panel = screen.getByRole("tabpanel");
    fireEvent.click(within(panel).getByRole("button", { name: "Supprimer l'instance" }));
    fireEvent.click(within(within(panel).getByRole("alertdialog")).getByRole("button", { name: "Supprimer" }));
    await waitFor(() => expect(navigate).toHaveBeenCalledWith("main"));
    expect(del).toHaveBeenCalledWith("inst-aeronautics");
  });
});

describe("Page modpack : onglet Logs", () => {
  it("charge l'historique, suit onLaunchLog et copie", async () => {
    let push: (e: LaunchLogEvent) => void = () => {};
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    setup({ instancesLogs: async () => "ligne 1\nligne 2", onLaunchLog: (cb) => { push = cb; return () => {}; } });
    await ready();
    fireEvent.click(tab("Logs"));
    const log = await screen.findByRole("log", { name: "Journal du jeu" });
    const rows = () => Array.from(log.querySelectorAll(".dr-line")).map((r) => r.textContent);
    await waitFor(() => expect(rows()).toEqual(["ligne 1", "ligne 2"]));
    act(() => push({ id: "inst-aeronautics", line: "ligne 3" }));
    act(() => push({ id: "autre", line: "ignorée" }));
    expect(rows()).toEqual(["ligne 1", "ligne 2", "ligne 3"]);
    fireEvent.click(screen.getByRole("button", { name: "Copier les logs" }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith("ligne 1\nligne 2\nligne 3"));
    expect(await screen.findByRole("button", { name: "Logs copiés" })).toBeTruthy();
    // Essentiel seulement : ni « Vider l'affichage » ni « Suivre en direct » (le panneau suit le bas tout seul).
    expect(screen.queryByRole("button", { name: "Vider l'affichage" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Suivre en direct" })).toBeNull();
  });

  it("recherche : filtre les lignes, surligne, compte, Échap efface", async () => {
    setup({ instancesLogs: async () => "[10:00:00] [main/INFO]: Loaded Sodium\n[10:00:01] [main/INFO]: autre chose\n[10:00:02] [main/WARN]: sodium lent" }, { id: "inst-aeronautics", tab: "logs" });
    const log = await screen.findByRole("log", { name: "Journal du jeu" });
    await waitFor(() => expect(log.querySelectorAll(".dr-line")).toHaveLength(3));
    const box = screen.getByRole("searchbox", { name: "Rechercher dans les logs" });
    fireEvent.change(box, { target: { value: "SODIUM" } });
    await waitFor(() => expect(log.querySelectorAll(".dr-line")).toHaveLength(2));
    expect(Array.from(log.querySelectorAll("mark")).map((m) => m.textContent)).toEqual(["Sodium", "sodium"]);
    expect(screen.getByText("2 résultats")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Avertissements (1)" }));
    await waitFor(() => expect(log.querySelectorAll(".dr-line")).toHaveLength(1));
    fireEvent.change(box, { target: { value: "introuvable" } });
    expect(await screen.findByText("Aucune ligne ne contient « introuvable ».")).toBeTruthy();
    fireEvent.keyDown(box, { key: "Escape" });
    expect((box as HTMLInputElement).value).toBe("");
  });

  it("filtre par niveau", async () => {
    setup({ instancesLogs: async () => "[10:00:00] [main/INFO]: ok\n[10:00:01] [main/ERROR]: boom" }, { id: "inst-aeronautics", tab: "logs" });
    const log = await screen.findByRole("log", { name: "Journal du jeu" });
    await waitFor(() => expect(log.querySelectorAll(".dr-line")).toHaveLength(2));
    // Compteurs par niveau sur les boutons du filtre.
    expect(screen.getByRole("button", { name: "Avertissements (0)" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Erreurs (1)" }));
    expect(log.querySelectorAll(".dr-line")).toHaveLength(1);
    expect(log.querySelector(".dr-line.is-error")).toBeTruthy();
  });
});
