import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { createFakeServices, FAKE_MANIFEST_HASH } from "../../services/fake";
import { goBack as routerGoBack, resetHistory } from "../../app/router";
import { setup, P, startJoin } from "./joinRender";

afterEach(cleanup);

describe("Join : transfert", () => {
  it("Rejoindre appelle joinStart puis affiche la progression dans la même page", async () => {
    const { services, navigate, emit } = setup({ joinPlay: vi.fn(async () => {}) });
    const spy = vi.spyOn(services, "joinStart");
    await startJoin();
    expect(spy).toHaveBeenCalledWith("pk-alex", FAKE_MANIFEST_HASH, true, 0);
    expect(navigate).not.toHaveBeenCalled();
    emit(P());
    expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("28");
    expect(screen.getByText("2. Réception des fichiers").closest("li")?.getAttribute("aria-current")).toBe("step");
    expect(screen.queryByRole("button", { name: "Rejoindre et jouer" })).toBeNull();
  });

  it("fin du transfert : joinPlay automatique puis accueil", async () => {
    const play = vi.fn(async (_f: string, _i: string) => {});
    const { navigate, emit } = setup({ joinPlay: play });
    await startJoin();
    emit(P({ phase: "done", files_done: 40, bytes_done: 1_200_000_000, speed_bps: 0 }));
    await waitFor(() => expect(navigate).toHaveBeenCalledWith("main"));
    expect(play).toHaveBeenCalledTimes(1);
    expect(play.mock.calls[0][0]).toBe("pk-alex");
    // Instance invitée : désignée par le backend (vide), jamais la première instance de la liste.
    expect(play.mock.calls[0][1]).toBe("");
  });

  it("écran quitté pendant le lancement : joinPlay se termine sans renvoyer à l'accueil", async () => {
    let finish: () => void = () => {};
    const play = vi.fn(() => new Promise<void>((r) => { finish = r; }));
    const { navigate, emit, unmount } = setup({ joinPlay: play });
    await startJoin();
    emit(P({ phase: "done" }));
    await waitFor(() => expect(play).toHaveBeenCalledTimes(1));
    unmount();
    await act(async () => { finish(); await Promise.resolve(); });
    expect(navigate).not.toHaveBeenCalled();
  });

  it("écran quitté pendant le lancement : un échec de joinPlay est avalé sans erreur ni navigation", async () => {
    let fail: (e: Error) => void = () => {};
    const play = vi.fn(() => new Promise<void>((_, r) => { fail = r; }));
    const err = vi.spyOn(console, "error").mockImplementation(() => {});
    const { navigate, emit, unmount } = setup({ joinPlay: play });
    await startJoin();
    emit(P({ phase: "done" }));
    await waitFor(() => expect(play).toHaveBeenCalledTimes(1));
    unmount();
    await act(async () => { fail(new Error("boum")); await Promise.resolve(); });
    expect(navigate).not.toHaveBeenCalled();
    expect(err).not.toHaveBeenCalled();
    err.mockRestore();
  });

  it("autre ami ouvert pendant le lancement (écran non démonté) : pas de retour forcé à l'accueil", async () => {
    let finish: () => void = () => {};
    const play = vi.fn(() => new Promise<void>((r) => { finish = r; }));
    const { navigate, emit, setParams } = setup({ joinPlay: play });
    await startJoin();
    emit(P({ phase: "done" }));
    await waitFor(() => expect(play).toHaveBeenCalledTimes(1));
    setParams({ friend: "pk-autre" });
    await act(async () => { finish(); await Promise.resolve(); });
    expect(navigate).not.toHaveBeenCalled();
  });

  it("échec de la connexion au jeu : message sur place puis Réessayer", async () => {
    const play = vi.fn().mockRejectedValueOnce(new Error("Ton ami est hors ligne.")).mockResolvedValue(undefined);
    const { navigate, emit } = setup({ joinPlay: play });
    await startJoin();
    emit(P({ phase: "done" }));
    expect((await screen.findAllByRole("alert")).some((a) => /est hors ligne\./.test(a.textContent ?? ""))).toBe(true);
    expect(navigate).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Réessayer" }));
    await waitFor(() => expect(navigate).toHaveBeenCalledWith("main"));
  });

  it("échec identifié : erreur sur place (textes d'Erreur), pas de navigation, Réessayer relance joinStart", async () => {
    const start = vi.fn(async () => {});
    const { navigate, emit } = setup({ joinStart: start });
    await startJoin();
    emit(P({ phase: "failed", error: "intégrité : aero.jar corrompu" }));
    expect(screen.getByRole("alert").textContent).toContain("aero.jar");
    expect(screen.getByRole("alert").textContent).toMatch(/ne correspond pas/);
    expect(navigate).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Réessayer" }));
    await waitFor(() => expect(start).toHaveBeenCalledTimes(2));
    expect(screen.getByRole("status").textContent).toBe("Préparation en cours");
  });

  it("Réessayer après un changement chez l'ami : nouveau plan, et retour au plan s'il y a des fichiers à accepter", async () => {
    const base = createFakeServices({ tickMs: 0 });
    const start = vi.fn(async () => {});
    const plan = vi.fn(() => base.joinPlan("x"));
    const { emit } = setup({ joinStart: start, joinPlan: plan });
    await startJoin();
    plan.mockImplementation(async () => ({ ...(await base.joinPlan("x")), manifest_hash: "e".repeat(64) }));
    emit(P({ phase: "failed", error: "Un fichier a changé chez ton ami pendant le transfert : réessaie dans un instant" }));
    fireEvent.click(await screen.findByRole("button", { name: "Réessayer" }));
    expect(await screen.findByText(/a changé : vérifie le nouveau plan/)).toBeTruthy();
    expect(start).toHaveBeenCalledTimes(1);
    expect((screen.getByRole("checkbox", { name: /confiance/ }) as HTMLInputElement).checked).toBe(false);
  });

  it("panneau de transfert : barre accessible, annonce live limitée à la phase, préparation et lancement", async () => {
    const { emit } = setup();
    await startJoin();
    expect(screen.getByRole("status").textContent).toBe("Préparation en cours");
    emit(P());
    const bar = screen.getByRole("progressbar");
    expect(bar.getAttribute("aria-valuemin")).toBe("0");
    expect(bar.getAttribute("aria-valuemax")).toBe("100");
    expect((bar.getAttribute("aria-valuetext") ?? "").replace(/[\u202f\u00a0]/g, " ")).toContain("12 / 40 fichiers · 340 Mo / 1,2 Go · 8 Mo/s");
    const live = screen.getByRole("status");
    expect(live.textContent).toBe("Réception des fichiers");
    emit(P({ files_done: 20, bytes_done: 500_000_000 }));
    expect(live.textContent).toBe("Réception des fichiers");
    emit(P({ phase: "verifying" }));
    expect(live.textContent).toBe("Vérification d'intégrité");
    emit(P({ phase: "launching" }));
    expect(live.textContent).toBe("Lancement du jeu");
    expect(screen.queryByRole("button", { name: "Pause" })).toBeNull();
  });

  it("pause puis reprise : joinPause / joinResume, l'étape en cours reste la réception", async () => {
    const pause = vi.fn(async () => {});
    const resume = vi.fn(async () => {});
    const { emit } = setup({ joinPause: pause, joinResume: resume });
    await startJoin();
    emit(P());
    fireEvent.click(screen.getByRole("button", { name: "Pause" }));
    await waitFor(() => expect(pause).toHaveBeenCalled());
    emit(P({ phase: "paused", speed_bps: 0 }));
    expect(screen.getByRole("status").textContent).toBe("Transfert en pause");
    expect(screen.getByText("2. Réception des fichiers").closest("li")?.getAttribute("aria-current")).toBe("step");
    fireEvent.click(screen.getByRole("button", { name: "Reprendre" }));
    await waitFor(() => expect(resume).toHaveBeenCalled());
  });

  it("échec : message réel, bloc Détails et chemin du journal", async () => {
    let det: (e: { step: string; message: string; details: string; log_file: string }) => void = () => {};
    const { emit } = setup({ onTransferErrorDetails: (c: typeof det) => { det = c; return () => {}; } } as never);
    await startJoin();
    act(() => det({ step: "Réception", message: "Réception : réponse inattendue de l'hôte", details: "étape: Réception | détail: reset", log_file: "C:\\logs\\join-errors.log" }));
    emit(P({ phase: "failed", error: "Réception : réponse inattendue de l'hôte" }));
    expect((await screen.findByRole("alert")).textContent).toMatch(/^Réception : réponse inattendue de l'hôte/);
    expect(screen.getByText("Détails")).toBeTruthy();
    expect(screen.getByLabelText("Détails de l'erreur").textContent).toContain("détail: reset");
    expect(screen.getByRole("button", { name: "Copier" })).toBeTruthy();
    expect(screen.getByText(/join-errors\.log/)).toBeTruthy();
  });

  it("échec sur Java ou le réseau : message réel sur place, jamais pris pour un départ de l'ami", async () => {
    const { navigate, emit } = setup();
    await startJoin();
    emit(P({ phase: "failed", error: "Java 21 introuvable : l'ami attend" }));
    expect(screen.getByRole("alert").textContent).toContain("Java 21 introuvable");
    expect(screen.queryByText(/s'est déconnecté/)).toBeNull();
    expect(navigate).not.toHaveBeenCalled();
  });

  it("mods inconnus reçus pendant le transfert (transfer://unknown_mods) : liste affichée", async () => {
    let push: (e: { instance_id: string; unknown_mods: string[] }) => void = () => {};
    setup({ onUnknownMods: (cb) => { push = cb; return () => {}; } });
    await startJoin();
    act(() => push({ instance_id: "i1", unknown_mods: ["mods/maison-recue.jar"] }));
    expect(screen.getByRole("note").textContent).toContain("mods/maison-recue.jar");
  });

  it("échec inconnu : message réel, Retour à l'accueil", async () => {
    const { navigate, emit } = setup();
    await startJoin();
    emit(P({ phase: "failed", error: "Réception : réponse inattendue" }));
    expect(screen.getByRole("alert").textContent).toContain("Réception : réponse inattendue");
    fireEvent.click(screen.getByRole("button", { name: "Retour à l'accueil" }));
    expect(navigate).toHaveBeenCalledWith("main");
  });

  it("annulation pendant le transfert : confirmation puis joinCancel, Échap sans effet", async () => {
    const cancel = vi.fn(async () => {});
    const { navigate, goBack, emit } = setup({ joinCancel: cancel });
    await startJoin();
    emit(P());
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(goBack).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Annuler" }));
    fireEvent.click(screen.getByRole("button", { name: "Continuer l'installation" }));
    expect(cancel).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Annuler" }));
    fireEvent.click(screen.getByRole("button", { name: "Oui, annuler" }));
    await waitFor(() => expect(navigate).toHaveBeenCalledWith("main"));
    expect(cancel).toHaveBeenCalled();
  });

  describe("Retour pendant le transfert (vrai routeur)", () => {
    const back = () => act(() => { routerGoBack(); });

    it("Retour, Alt+← ou souris 3 ouvrent la confirmation ; Continuer garde le transfert et le lancement auto", async () => {
      const cancel = vi.fn(async () => {});
      const play = vi.fn(async (_f: string, _i: string) => {});
      const { navigate, emit } = setup({ joinCancel: cancel, joinPlay: play });
      await startJoin();
      emit(P());
      expect(screen.queryByText(/Annuler l'installation/)).toBeNull();
      back();
      expect(screen.getByText(/Annuler l'installation/)).toBeTruthy();
      fireEvent.click(screen.getByRole("button", { name: "Continuer l'installation" }));
      expect(screen.queryByText(/Annuler l'installation/)).toBeNull();
      expect(cancel).not.toHaveBeenCalled();
      expect(navigate).not.toHaveBeenCalled();
      // même chaîne que le Shell : Alt+← et souris passent par goBack()
      const onKey = (e: KeyboardEvent) => { if (e.altKey && e.key === "ArrowLeft") routerGoBack(); };
      window.addEventListener("keydown", onKey);
      fireEvent.keyDown(window, { key: "ArrowLeft", altKey: true });
      window.removeEventListener("keydown", onKey);
      expect(screen.getByText(/Annuler l'installation/)).toBeTruthy();
      fireEvent.click(screen.getByRole("button", { name: "Continuer l'installation" }));
      // le transfert se termine : confirmation fermée, lancement automatique conservé
      emit(P({ phase: "done", files_done: 40, bytes_done: 1_200_000_000, speed_bps: 0 }));
      await waitFor(() => expect(play).toHaveBeenCalledTimes(1));
      await waitFor(() => expect(navigate).toHaveBeenCalledWith("main"));
    });

    it("« Oui, annuler » : joinCancel puis accueil", async () => {
      const cancel = vi.fn(async () => {});
      const { navigate, emit } = setup({ joinCancel: cancel });
      await startJoin();
      emit(P());
      back();
      fireEvent.click(screen.getByRole("button", { name: "Oui, annuler" }));
      await waitFor(() => expect(navigate).toHaveBeenCalledWith("main"));
      expect(cancel).toHaveBeenCalledTimes(1);
    });

    it("pendant la préparation (avant le premier événement), Retour est déjà gardé", async () => {
      setup();
      await startJoin();
      back();
      expect(await screen.findByText(/Annuler l'installation/)).toBeTruthy();
    });

    it("échec ou fin : la confirmation se ferme et Retour redevient libre ; Réessayer réarme la garde", async () => {
      const { emit } = setup();
      window.location.hash = "#/main"; resetHistory();
      window.location.hash = "#/join?friend=pk-alex"; window.dispatchEvent(new HashChangeEvent("hashchange"));
      await startJoin();
      emit(P());
      back();
      expect(await screen.findByText(/Annuler l'installation/)).toBeTruthy();
      emit(P({ phase: "failed", error: "Réception : réponse inattendue" }));
      expect(screen.queryByText(/Annuler l'installation/)).toBeNull();
      back();
      expect(window.location.hash).toBe("#/main");
    });

    it("démonté : la garde est levée", async () => {
      const { emit, unmount } = setup();
      window.location.hash = "#/main"; resetHistory();
      window.location.hash = "#/join?friend=pk-alex"; window.dispatchEvent(new HashChangeEvent("hashchange"));
      await startJoin();
      emit(P());
      unmount();
      back();
      expect(window.location.hash).toBe("#/main");
    });
  });
});
