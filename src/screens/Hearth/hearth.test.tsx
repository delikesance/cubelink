import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { ShellContext } from "../../app/context";
import { createFakeServices } from "../../services/fake";
import { HearthSection } from "./HearthSection";
import { HearthMoments } from "./Moments";
import Hearth from "./index";
import { parseConfirmHost, parseHeadUnavailable } from "./format";
import { shell, home } from "./hearthRender";

afterEach(cleanup);

describe("Accueil : serveurs de groupe", () => {
  it("sans groupe : texte d'accueil et bouton de création", async () => {
    const { navigate } = home();
    await screen.findByText(/Un monde partagé avec tes amis/);
    fireEvent.click(screen.getByRole("button", { name: "Créer un serveur" }));
    expect(navigate).toHaveBeenCalledWith("hearth", { new: "1" });
  });

  it("interrupteur coupé : la section est masquée, et revient une fois activée", async () => {
    const services = createFakeServices({ tickMs: 0 });
    await services.hearthSetEnabled(false);
    render(<HearthSection services={services} navigate={vi.fn()} />);
    await waitFor(() => expect(services.hearthCalls.some((c) => c.kind === "SetEnabled")).toBe(true));
    await act(async () => { await Promise.resolve(); });
    expect(screen.queryByRole("region", { name: "Serveurs de groupe" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Créer un serveur" })).toBeNull();
    await act(async () => { await services.hearthSetEnabled(true); });
    await screen.findByRole("button", { name: "Créer un serveur" });
  });

  it("idle : « Personne ne joue » et un seul bouton Jouer ; la page du serveur s'ouvre par le lien", async () => {
    const { navigate } = home({ id: "g1", name: "Les copains" });
    const card = await screen.findByRole("listitem", { name: "Serveur Les copains" });
    expect(within(card).getByText("Personne ne joue")).toBeTruthy();
    expect(within(card).getAllByRole("button").map((b) => b.textContent)).toEqual(["Jouer", "Page du serveur"]);
    fireEvent.click(within(card).getByRole("button", { name: "Page du serveur Les copains" }));
    expect(navigate).toHaveBeenCalledWith("hearth", { id: "g1" });
  });

  it("hosted : « X héberge · n joueurs » et Rejoindre appelle hearthPlay", async () => {
    const { services } = home({ id: "g1", name: "Les copains", state: "hosted", host: { public_key: "k", name: "Alex", online: true }, players: 2 });
    await screen.findByText("Alex héberge · 2 joueurs");
    fireEvent.click(screen.getByRole("button", { name: "Rejoindre sur Les copains" }));
    await waitFor(() => expect(services.hearthCalls.map((c) => c.kind)).toEqual(["Play"]));
  });

  it("états : mise à jour sans bouton, personne en ligne (on peut lancer), deux versions", async () => {
    const services = createFakeServices({ tickMs: 0 });
    services.seedHearth({ id: "a", name: "Sync", state: "syncing", progress: 42 });
    services.seedHearth({ id: "b", name: "Hors ligne", state: "blocked" });
    services.seedHearth({ id: "c", name: "Fourche", state: "fork" });
    render(<HearthSection services={services} navigate={vi.fn()} />);
    await screen.findByText("Mise à jour du monde 42 %");
    expect(screen.getByRole("progressbar", { name: /Sync/ }).getAttribute("aria-valuenow")).toBe("42");
    const blocked = screen.getByRole("listitem", { name: "Serveur Hors ligne" });
    expect(within(blocked).getByText("Aucun membre en ligne")).toBeTruthy();
    expect(within(blocked).getByText(/Tu peux lancer le serveur après une confirmation : ils le rejoindront à leur arrivée/)).toBeTruthy();
    expect(within(blocked).getByRole("button", { name: "Jouer sur Hors ligne" })).toBeTruthy();
    const fork = screen.getByRole("listitem", { name: "Serveur Fourche" });
    expect(within(fork).getByText("Deux versions existent")).toBeTruthy();
    expect(within(fork).getByRole("button", { name: "Choisir une version" })).toBeTruthy();
  });

  it("lancement : étape en cours sur le nombre d'étapes", async () => {
    home({ id: "g1", name: "Les copains", state: "launching", step: "Démarrage du serveur", step_index: 1, step_count: 3 });
    await screen.findByText("Étape 2 sur 3 : Démarrage du serveur");
  });

  it("partie mal terminée : reprise au point de reprise ou attendre", async () => {
    const { services } = home({
      id: "g1", name: "Les copains", state: "unclean",
      unclean: { holder: { public_key: "k", name: "Alex", online: false }, checkpoint_at: 1_760_000_000 },
    });
    services.setHearthEula(true);
    await screen.findByText("Partie mal terminée");
    fireEvent.click(screen.getByRole("button", { name: "Attendre" }));
    await waitFor(() => expect(services.hearthCalls).toEqual([{ kind: "UncleanChoice", args: ["g1", "wait"] }]));
    fireEvent.click(screen.getByRole("button", { name: /Jouer depuis le point de reprise/ }));
    await waitFor(() => expect(services.hearthCalls[1]).toEqual({ kind: "UncleanChoice", args: ["g1", "checkpoint"] }));
    await screen.findByText("Tu héberges · 1 joueur");
  });

  it("sans point de reprise : reprise à la dernière version", async () => {
    home({ id: "g1", name: "Les copains", state: "unclean", unclean: { holder: { public_key: "k", name: "Alex", online: false }, checkpoint_at: null } });
    await screen.findByRole("button", { name: /Jouer depuis la dernière version/ });
  });

  it("dernière version sans contenu : Attendre ferme la boîte, Jouer depuis la n° précédente repart de celle-ci", async () => {
    const { services } = home({ id: "g1", name: "Les copains" });
    services.setHearthEula(true);
    services.setHearthHeadUnavailable({ author: "Alice", head: 12, previous: 11 });
    fireEvent.click(await screen.findByRole("button", { name: "Jouer sur Les copains" }));
    const dlg = await screen.findByRole("dialog", { name: "La partie de Alice n'a pas fini d'être envoyée" });
    expect(within(dlg).getByText(/Personne de connecté n'a encore le monde de la n° 12/)).toBeTruthy();
    fireEvent.click(within(dlg).getByRole("button", { name: "Attendre Alice" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(services.hearthCalls.map((c) => c.kind)).toEqual(["Play"]);
    fireEvent.click(screen.getByRole("button", { name: "Jouer sur Les copains" }));
    fireEvent.click(await screen.findByRole("button", { name: "Jouer depuis la n° 11" }));
    await screen.findByText("Tu héberges · 1 joueur");
    expect(services.hearthCalls.map((c) => c.kind)).toEqual(["Play", "Play", "PlayFromPrevious"]);
  });

  it("dernière version sans contenu et aucune version complète : seulement Attendre", async () => {
    const { services } = home({ id: "g1", name: "Les copains" });
    services.setHearthEula(true);
    services.setHearthHeadUnavailable({ author: "Alice", head: 2, previous: null });
    fireEvent.click(await screen.findByRole("button", { name: "Jouer sur Les copains" }));
    const dlg = await screen.findByRole("dialog");
    expect(within(dlg).getByRole("button", { name: "Attendre Alice" })).toBeTruthy();
    expect(within(dlg).queryByRole("button", { name: /Jouer depuis/ })).toBeNull();
  });

  const duo = {
    members: [
      { public_key: "me", name: "Moi", online: true, is_me: true, is_creator: true, sync: "ok" as const, version: 1, unseen_days: null },
      { public_key: "b", name: "Bob", online: false, is_me: false, is_creator: false, sync: "ok" as const, version: 1, unseen_days: 2 },
    ],
  };

  it("aucun membre joignable (#93) : Jouer ouvre la confirmation, Annuler n'héberge rien", async () => {
    const { services } = home({ id: "g1", name: "Les copains", state: "blocked" }, duo);
    services.setHearthEula(true);
    fireEvent.click(await screen.findByRole("button", { name: "Jouer sur Les copains" }));
    const dlg = await screen.findByRole("dialog", { name: "Héberger sans les autres ?" });
    expect(within(dlg).getByText(/Aucun autre membre n'est joignable pour l'instant \(Bob\)/)).toBeTruthy();
    expect(within(dlg).getByText(/deux versions du monde et le groupe choisira laquelle garder/)).toBeTruthy();
    expect(document.activeElement).toBe(within(dlg).getByRole("button", { name: "Annuler" }));
    fireEvent.click(within(dlg).getByRole("button", { name: "Annuler" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    await act(async () => { await Promise.resolve(); });
    expect(services.hearthCalls).toEqual([{ kind: "Play", args: ["g1"] }]);
    expect(screen.queryByText("Tu héberges · 1 joueur")).toBeNull();
    // Un nouveau clic redemande : le clic ne vaut jamais confirmation.
    fireEvent.click(screen.getByRole("button", { name: "Jouer sur Les copains" }));
    await screen.findByRole("dialog", { name: "Héberger sans les autres ?" });
    expect(services.hearthCalls.map((c) => c.kind)).toEqual(["Play", "Play"]);
  });

  it("aucun membre joignable (#93) : Héberger quand même confirme puis relance Jouer, une seule fois", async () => {
    const { services } = home({ id: "g1", name: "Les copains", state: "blocked" }, duo);
    services.setHearthEula(true);
    fireEvent.click(await screen.findByRole("button", { name: "Jouer sur Les copains" }));
    fireEvent.click(await screen.findByRole("button", { name: "Héberger quand même" }));
    await screen.findByText("Tu héberges · 1 joueur");
    expect(services.hearthCalls.map((c) => c.kind)).toEqual(["Play", "ConfirmHost", "Play"]);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("confirmation puis contrat Minecraft : J'accepte relance Jouer sans redemander la confirmation", async () => {
    const { services } = home({ id: "g1", name: "Les copains", state: "blocked" }, duo);
    fireEvent.click(await screen.findByRole("button", { name: "Jouer sur Les copains" }));
    fireEvent.click(await screen.findByRole("button", { name: "Héberger quand même" }));
    fireEvent.click(await screen.findByRole("button", { name: "J'accepte" }));
    await screen.findByText("Tu héberges · 1 joueur");
    expect(services.hearthCalls.map((c) => c.kind)).toEqual(["Play", "ConfirmHost", "Play", "EulaAccept", "Play"]);
  });

  it("bail au mieux (#93) : la boîte dit combien de membres sont joignables", async () => {
    const { services } = home({ id: "g1", name: "Les copains" });
    services.setHearthEula(true);
    services.setHearthBestEffort({ acks: 2, members: 4, needed: 3 });
    fireEvent.click(await screen.findByRole("button", { name: "Jouer sur Les copains" }));
    const dlg = await screen.findByRole("dialog", { name: "Héberger sans les autres ?" });
    expect(within(dlg).getByText(/Seulement 2 membres sont joignables sur 4 \(toi compris\) : il en faut 3/)).toBeTruthy();
    fireEvent.click(within(dlg).getByRole("button", { name: "Héberger quand même" }));
    await screen.findByText("Tu héberges · 1 joueur");
    expect(services.hearthCalls.map((c) => c.kind)).toEqual(["Play", "ConfirmHost", "Play"]);
  });

  it("parseConfirmHost : lit les deux formats, ignore les autres erreurs", () => {
    expect(parseConfirmHost("confirm_host|alone|Bob;Chloé")).toEqual({ kind: "alone", offline: ["Bob", "Chloé"], unclean: null });
    expect(parseConfirmHost(new Error("confirm_host|alone|"))).toEqual({ kind: "alone", offline: [], unclean: null });
    expect(parseConfirmHost("confirm_host|alone|Bob|Bob")).toEqual({ kind: "alone", offline: ["Bob"], unclean: "Bob" });
    expect(parseConfirmHost("confirm_host|best_effort|2|4|3")).toEqual({ kind: "best_effort", acks: 2, members: 4, needed: 3 });
    expect(parseConfirmHost("confirm_host|best_effort|x|4|3")).toBeNull();
    expect(parseConfirmHost("head_unavailable|3||Alice")).toBeNull();
    expect(parseConfirmHost("Java introuvable.")).toBeNull();
  });

  it("parseHeadUnavailable : lit le format stable, ignore les autres erreurs", () => {
    expect(parseHeadUnavailable("head_unavailable|12|11|Alice")).toEqual({ author: "Alice", head: 12, previous: 11 });
    expect(parseHeadUnavailable(new Error("head_unavailable|3||Alice B"))).toEqual({ author: "Alice B", head: 3, previous: null });
    expect(parseHeadUnavailable("aucun membre du groupe n'est joignable")).toBeNull();
    expect(parseHeadUnavailable("head_unavailable|x|1|A")).toBeNull();
  });

  it("premier hébergement : la boîte du contrat Minecraft s'ouvre, J'accepte relance Jouer", async () => {
    const { services } = home({ id: "g1", name: "Les copains" });
    fireEvent.click(await screen.findByRole("button", { name: "Jouer sur Les copains" }));
    const dlg = await screen.findByRole("dialog", { name: "Contrat d'utilisation de Minecraft" });
    expect(within(dlg).getByRole("link").getAttribute("href")).toBe("https://aka.ms/MinecraftEULA");
    fireEvent.click(within(dlg).getByRole("button", { name: "J'accepte" }));
    await screen.findByText("Tu héberges · 1 joueur");
    expect(services.hearthCalls.map((c) => c.kind)).toEqual(["Play", "EulaAccept", "Play"]);
    expect(screen.queryByRole("dialog")).toBeNull();
    // Les fois suivantes, plus de question.
    fireEvent.click(screen.getByRole("button", { name: "Arrêter le serveur Les copains" }));
    await screen.findByText("Personne ne joue");
    fireEvent.click(screen.getByRole("button", { name: "Jouer sur Les copains" }));
    await screen.findByText("Tu héberges · 1 joueur");
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("refuser le contrat : rien n'est lancé", async () => {
    const { services } = home({ id: "g1", name: "Les copains" });
    fireEvent.click(await screen.findByRole("button", { name: "Jouer sur Les copains" }));
    fireEvent.click(await screen.findByRole("button", { name: "Annuler" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(services.hearthCalls.map((c) => c.kind)).toEqual(["Play"]);
    expect(screen.getByText("Personne ne joue")).toBeTruthy();
  });

  it("une erreur de lancement s'affiche sur la carte", async () => {
    const services = createFakeServices({ tickMs: 0 });
    services.seedHearth({ id: "g1", name: "Les copains" });
    services.hearthPlay = async () => { throw new Error("Java introuvable."); };
    render(<HearthSection services={services} navigate={vi.fn()} />);
    fireEvent.click(await screen.findByRole("button", { name: "Jouer sur Les copains" }));
    expect((await screen.findByRole("alert")).textContent).toBe("Java introuvable.");
  });
});

describe("Moments du groupe", () => {
  it("invitation : Rejoindre le groupe l'accepte et la carte apparaît ; Plus tard la masque sans la supprimer", async () => {
    const services = createFakeServices({ tickMs: 0 });
    render(<><HearthSection services={services} navigate={vi.fn()} /><HearthMoments services={services} /></>);
    await screen.findByText(/Un monde partagé/);
    act(() => { services.emitHearthInvite({ group_id: "g9", name: "Les potes" }); });
    const dlg = await screen.findByRole("dialog", { name: "Invitation à un serveur de groupe" });
    expect(within(dlg).getByText(/t'invite dans le groupe/)).toBeTruthy();
    fireEvent.click(within(dlg).getByRole("button", { name: "Plus tard" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect((await services.hearthInvites()).length).toBe(1);
    act(() => { services.emitHearthInvite({ group_id: "g10", name: "Les autres" }); });
    fireEvent.click(await screen.findByRole("button", { name: "Rejoindre le groupe" }));
    await screen.findByRole("listitem", { name: "Serveur Les autres" });
    expect(services.hearthCalls).toEqual([{ kind: "InviteAccept", args: ["g10"] }]);
  });

  it("passation : l'hôte s'arrête, Reprendre le serveur lance hearthPlay", async () => {
    const services = createFakeServices({ tickMs: 0 });
    services.seedHearth({ id: "g1", name: "Les copains" });
    services.setHearthEula(true);
    render(<HearthMoments services={services} />);
    await act(async () => {});
    act(() => { services.emitHearthHandover({ group_id: "g1", name: "Les copains", from_name: "Alex" }); });
    const dlg = await screen.findByRole("dialog", { name: "L'hôte a arrêté le serveur" });
    expect(within(dlg).getByText(/Alex/)).toBeTruthy();
    fireEvent.click(within(dlg).getByRole("button", { name: "Reprendre le serveur" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(services.hearthCalls.map((c) => c.kind)).toEqual(["Play"]);
  });

  it("serveur resté ouvert : arrêter, ou garder (et toujours garder)", async () => {
    const services = createFakeServices({ tickMs: 0 });
    services.seedHearth({ id: "g1", name: "Les copains", state: "hosting" });
    render(<HearthMoments services={services} />);
    await act(async () => {});
    act(() => { services.emitHearthHostPrompt({ group_id: "g1", name: "Les copains", players: 2 }); });
    let dlg = await screen.findByRole("alertdialog", { name: "Ton serveur est encore ouvert" });
    expect(within(dlg).getByText(/2 joueurs sont encore/)).toBeTruthy();
    fireEvent.click(within(dlg).getByRole("checkbox"));
    fireEvent.click(within(dlg).getByRole("button", { name: "Garder le serveur ouvert" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(services.hearthCalls).toEqual([{ kind: "SetBackground", args: ["g1", true] }]);
    act(() => { services.emitHearthHostPrompt({ group_id: "g1", name: "Les copains", players: 1 }); });
    dlg = await screen.findByRole("alertdialog", { name: "Ton serveur est encore ouvert" });
    fireEvent.click(within(dlg).getByRole("button", { name: "Arrêter le serveur" }));
    await waitFor(() => expect(services.hearthCalls[1]).toEqual({ kind: "Stop", args: ["g1"] }));
  });
});

describe("Mémoire du PC", () => {
  it("avertissement de mémoire : message affiché, non bloquant, « Compris » le ferme", async () => {
    const services = createFakeServices({ tickMs: 0 });
    render(<HearthMoments services={services} />);
    await act(async () => {});
    act(() => { services.emitHearthRamWarning({ group_id: "g1", name: "Les copains", message: "Ton PC a 16 Go de mémoire : le serveur et le jeu risquent d'en manquer." }); });
    const dlg = await screen.findByRole("dialog", { name: "Ton PC risque de manquer de mémoire" });
    expect(within(dlg).getByText(/Ton PC a 16 Go de mémoire/)).toBeTruthy();
    expect(within(dlg).getByText(/démarre quand même/)).toBeTruthy();
    fireEvent.click(within(dlg).getByRole("button", { name: "Compris" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(services.hearthCalls).toEqual([]);
  });
});

describe("Création d'un serveur", () => {
  it("trois étapes : monde, membres, ce qui change ; puis création et ouverture de la page", async () => {
    const services = createFakeServices({ tickMs: 0 });
    const s = shell(services, { new: "1" });
    render(<ShellContext.Provider value={s.value}><Hearth /></ShellContext.Provider>);
    expect(await screen.findByRole("heading", { name: "Choisis le monde du groupe" })).toBeTruthy();
    await screen.findByRole("radio", { name: /Monde de survie/ });
    fireEvent.click(screen.getByRole("radio", { name: /Monde de survie/ }));
    fireEvent.click(screen.getByRole("button", { name: "Suivant" }));

    expect(await screen.findByRole("heading", { name: "Qui joue sur ce serveur ?" })).toBeTruthy();
    expect((screen.getByRole("button", { name: "Suivant" }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(screen.getByRole("checkbox", { name: /Alex/ }));
    fireEvent.click(screen.getByRole("button", { name: "Suivant" }));

    expect(await screen.findByRole("heading", { name: "Ce qui change pour le groupe" })).toBeTruthy();
    expect(screen.getByText(/412 Mo à télécharger chez 1 membre/)).toBeTruthy();
    expect(screen.getByText("Connexion requise.")).toBeTruthy();
    expect(screen.getByText("Mods figés.")).toBeTruthy();
    expect(screen.getByText("Un seul bouton Jouer.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Créer et inviter" }));
    await waitFor(() => expect(s.navigate).toHaveBeenCalledWith("hearth", { id: "grp-1" }));
    const call = services.hearthCalls[0]!.args[0] as { name: string; instanceId: string; world: string | null; members: string[] };
    expect(call).toMatchObject({ name: "Create: Aeronautics", instanceId: "inst-aeronautics", world: "Monde de survie" });
    expect(call.members).toHaveLength(1);
  });

  it("Retour revient à l'étape précédente ; Annuler quitte la création", async () => {
    const services = createFakeServices({ tickMs: 0 });
    const s = shell(services, { new: "1" });
    render(<ShellContext.Provider value={s.value}><Hearth /></ShellContext.Provider>);
    await screen.findByRole("radio", { name: /Nouveau monde/ });
    fireEvent.click(screen.getByRole("button", { name: "Suivant" }));
    await screen.findByRole("heading", { name: "Qui joue sur ce serveur ?" });
    fireEvent.click(screen.getByRole("button", { name: "Retour" }));
    await screen.findByRole("heading", { name: "Choisis le monde du groupe" });
    fireEvent.click(screen.getByRole("button", { name: "Annuler" }));
    expect(s.goBack).toHaveBeenCalledWith("main");
  });
});
