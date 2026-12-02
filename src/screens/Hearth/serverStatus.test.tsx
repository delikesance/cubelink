import { afterEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { home, page, me, noor, clickQuitter } from "./hearthRender";

afterEach(cleanup);

describe("Page du serveur : fin de partie, plantage, voix, groupe inconnu", () => {
  const orphan = { id: "1763600000", at: 1_763_600_000, played_secs: 480, base_number: 11, size_bytes: 52_000_000 };
  it("fin de partie non publiée (#61) : bandeau, Publier appelle hearthOrphanPublish et le bandeau disparaît", async () => {
    const { services } = page({ id: "g1" }, { id: "g1", name: "Les copains" }, { orphans: [orphan] });
    await screen.findByRole("heading", { name: "Une fin de partie n'a pas été publiée" });
    expect(screen.getByText(/partie de la version 11/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /^Publier la fin de partie/ }));
    await waitFor(() => expect(services.hearthCalls).toEqual([{ kind: "OrphanPublish", args: ["g1", "1763600000"] }]));
    await waitFor(() => expect(screen.queryByRole("heading", { name: "Une fin de partie n'a pas été publiée" })).toBeNull());
  });
  it("fin de partie non publiée : Supprimer demande confirmation avant d'appeler hearthOrphanDiscard", async () => {
    const { services } = page({ id: "g1" }, { id: "g1", name: "Les copains" }, { orphans: [orphan] });
    fireEvent.click(await screen.findByRole("button", { name: /^Supprimer la fin de partie/ }));
    const dlg = await screen.findByRole("alertdialog");
    expect(services.hearthCalls).toEqual([]);
    fireEvent.click(within(dlg).getByRole("button", { name: "Annuler" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(services.hearthCalls).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: /^Supprimer la fin de partie/ }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Supprimer" }));
    await waitFor(() => expect(services.hearthCalls).toEqual([{ kind: "OrphanDiscard", args: ["g1", "1763600000"] }]));
    await waitFor(() => expect(screen.queryByRole("heading", { name: "Une fin de partie n'a pas été publiée" })).toBeNull());
  });
  it("Quitter avec une fin de partie non publiée : boîte « Quitter quand même », rien n'est supprimé avant", async () => {
    const { services, navigate } = page({ id: "g1" }, { id: "g1", name: "Les copains" }, { orphans: [orphan], members: [{ ...me }, { ...noor }] });
    fireEvent.click(within(await clickQuitter()).getByRole("button", { name: "Quitter" }));
    const dlg = await screen.findByText(/supprimée avec le monde/).then(() => screen.getByRole("alertdialog"));
    expect(services.hearthCalls).toEqual([{ kind: "Leave", args: ["g1"] }]);
    expect(navigate).not.toHaveBeenCalled();
    fireEvent.click(within(dlg).getByRole("button", { name: "Quitter quand même" }));
    await waitFor(() => expect(services.hearthCalls).toEqual([{ kind: "Leave", args: ["g1"] }, { kind: "Leave", args: ["g1", true] }]));
    await waitFor(() => expect(navigate).toHaveBeenCalledWith("main"));
  });
  it("accueil : la carte signale une fin de partie non publiée et ouvre la page du serveur", async () => {
    const { navigate } = home({ id: "g1", name: "Les copains", orphans: 1 });
    const card = await screen.findByRole("listitem", { name: "Serveur Les copains" });
    expect(within(card).getByText(/Une fin de partie n'a pas été publiée/)).toBeTruthy();
    fireEvent.click(within(card).getByRole("button", { name: /Voir la fin de partie non publiée/ }));
    expect(navigate).toHaveBeenCalledWith("hearth", { id: "g1" });
  });
  const alexCrash = { public_key: "k", name: "Alex", online: false };
  it("plantage du serveur d'un ami (#98) : la carte et la page disent le mod probable", async () => {
    home({ id: "g1", name: "Les copains", crash: { host: alexCrash, mine: false, mod_hint: "Sodium (sodium)" } });
    const card = await screen.findByRole("listitem", { name: "Serveur Les copains" });
    expect(within(card).getByText("Le serveur de Alex a planté (mod probable : Sodium (sodium)).")).toBeTruthy();
  });
  it("plantage sans mod connu : cause inconnue ; chez l'hôte, le monde est gardé de côté", async () => {
    page({ id: "g1" }, { id: "g1", name: "Les copains", crash: { host: { ...alexCrash, name: "Toi" }, mine: true, mod_hint: null }, orphans: 1 }, { orphans: [orphan] });
    await screen.findByText("Ton serveur a planté (cause inconnue).");
    expect(screen.getByText(/gardé de côté sur ce PC/)).toBeTruthy();
    expect(screen.getByRole("heading", { name: "Une fin de partie n'a pas été publiée" })).toBeTruthy();
  });
  it("sans plantage connu, aucun message", async () => {
    home({ id: "g1", name: "Les copains" });
    await screen.findByRole("listitem", { name: "Serveur Les copains" });
    expect(screen.queryByText(/a planté/)).toBeNull();
  });
  it("chat vocal (§ 6.7) : la carte et la page disent que le mod n'est pas pris en charge", async () => {
    home({ id: "g1", name: "Les copains", voice_unsupported: true });
    const card = await screen.findByRole("listitem", { name: "Serveur Les copains" });
    expect(within(card).getByText(/Chat vocal non pris en charge/)).toBeTruthy();
    cleanup();
    page({ id: "g1" }, { id: "g1", name: "Les copains", voice_unsupported: true });
    expect(await screen.findByText("Chat vocal non pris en charge")).toBeTruthy();
  });
  it("sans chat vocal dans le modpack, aucun message de voix", async () => {
    home({ id: "g1", name: "Les copains" });
    await screen.findByRole("listitem", { name: "Serveur Les copains" });
    expect(screen.queryByText(/Chat vocal/)).toBeNull();
  });
  it("groupe inconnu : message et retour à l'accueil", async () => {
    const { navigate } = page({ id: "absent" });
    expect((await screen.findByRole("alert")).textContent).toMatch(/introuvable/);
    fireEvent.click(screen.getByRole("button", { name: "Retour à l'accueil" }));
    expect(navigate).toHaveBeenCalledWith("main");
  });
  it("sans paramètre : retour à l'accueil", async () => {
    const { navigate } = page({});
    await waitFor(() => expect(navigate).toHaveBeenCalledWith("main"));
  });
});
