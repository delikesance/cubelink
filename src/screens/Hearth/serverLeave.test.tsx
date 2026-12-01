import { afterEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { ShellContext } from "../../app/context";
import { createFakeServices } from "../../services/fake";
import { HearthLeaveError } from "../../services/types";
import Hearth from "./index";
import { shell, me, noor, twoMembers, clickQuitter } from "./hearthRender";

afterEach(cleanup);

describe("Page du serveur : quitter", () => {
  it("Quitter (ma ligne de Membres) : départ annoncé au groupe, retour à l'accueil", async () => {
    const { services, s } = twoMembers("g3");
    const dlg = await clickQuitter();
    expect(within(dlg).getByText(/Le serveur continue pour les autres membres/)).toBeTruthy();
    expect(within(dlg).getByText(/même si c'est toi qui l'as créé/)).toBeTruthy();
    fireEvent.click(within(dlg).getByRole("button", { name: "Quitter" }));
    await waitFor(() => expect(services.hearthCalls).toEqual([{ kind: "Leave", args: ["g3"] }]));
    await waitFor(() => expect(s.navigate).toHaveBeenCalledWith("main"));
  });
  it("Quitter seul dans le groupe : boîte « dernier membre » véridique, hearthLeave non appelé, Supprimer efface", async () => {
    const services = createFakeServices({ tickMs: 0 });
    services.seedHearth({ id: "g5", name: "Les copains" }, { members: [{ ...me }] });
    const s = shell(services, { id: "g5" });
    render(<ShellContext.Provider value={s.value}><Hearth /></ShellContext.Provider>);
    const dlg = await clickQuitter();
    expect(within(dlg).getByText(/dernier membre/)).toBeTruthy();
    expect(within(dlg).queryByText(/continue pour les autres/)).toBeNull();
    expect(services.hearthCalls).toEqual([]);
    fireEvent.click(within(dlg).getByRole("button", { name: "Supprimer le monde" }));
    await waitFor(() => expect(services.hearthCalls).toEqual([{ kind: "Forget", args: ["g5"] }]));
    await waitFor(() => expect(s.navigate).toHaveBeenCalledWith("main"));
  });
  it("Quitter seul dans le groupe, puis Annuler : aucun appel, le monde reste", async () => {
    const services = createFakeServices({ tickMs: 0 });
    services.seedHearth({ id: "g6", name: "Les copains" }, { members: [{ ...me }] });
    const s = shell(services, { id: "g6" });
    render(<ShellContext.Provider value={s.value}><Hearth /></ShellContext.Provider>);
    const dlg = await clickQuitter();
    fireEvent.click(within(dlg).getByRole("button", { name: "Annuler" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(services.hearthCalls).toEqual([]);
    expect(s.navigate).not.toHaveBeenCalled();
  });
  it("Quitter : le dernier membre l'apprend du serveur (les autres sont partis entre-temps) : même boîte, rien supprimé avant le clic", async () => {
    const { services, s } = twoMembers("g7", async () => { throw new HearthLeaveError("last_member"); });
    fireEvent.click(within(await clickQuitter()).getByRole("button", { name: "Quitter" }));
    const dlg = await screen.findByText(/dernier membre/).then(() => screen.getByRole("alertdialog"));
    expect(within(dlg).getByRole("button", { name: "Supprimer le monde" })).toBeTruthy();
    expect(services.hearthCalls).toEqual([{ kind: "Leave", args: ["g7"] }]);
    expect(s.navigate).not.toHaveBeenCalled();
    fireEvent.click(within(dlg).getByRole("button", { name: "Supprimer le monde" }));
    await waitFor(() => expect(services.hearthCalls).toEqual([{ kind: "Leave", args: ["g7"] }, { kind: "Forget", args: ["g7"] }]));
    await waitFor(() => expect(s.navigate).toHaveBeenCalledWith("main"));
  });
  it("Quitter quand personne n'est joignable : seconde confirmation, Forget seulement après elle", async () => {
    const { services, s } = twoMembers("g4", async () => { throw new HearthLeaveError("unreachable"); });
    fireEvent.click(within(await clickQuitter()).getByRole("button", { name: "Quitter" }));
    const dlg = await screen.findByText(/ne leur sera pas annoncé/).then(() => screen.getByRole("alertdialog"));
    expect(services.hearthCalls).toEqual([{ kind: "Leave", args: ["g4"] }]);
    expect(s.navigate).not.toHaveBeenCalled();
    fireEvent.click(within(dlg).getByRole("button", { name: "Supprimer quand même" }));
    await waitFor(() => expect(services.hearthCalls).toEqual([{ kind: "Leave", args: ["g4"] }, { kind: "Forget", args: ["g4"] }]));
    await waitFor(() => expect(s.navigate).toHaveBeenCalledWith("main"));
  });
  it("Quitter alors que ma dernière partie n'est pas partie (#56) : boîte « Quitter quand même », hearthLeave rappelé avec force, rien n'est jeté avant", async () => {
    const services = createFakeServices({ tickMs: 0 });
    services.seedHearth({ id: "g10", name: "Les copains" }, { members: [{ ...me }, { ...noor }], settings: { keep_background: false, disk_bytes: 1, outbox_pending: 1, outbox_failed: null, instance_name: "x" } });
    const s = shell(services, { id: "g10" });
    render(<ShellContext.Provider value={s.value}><Hearth /></ShellContext.Provider>);
    fireEvent.click(within(await clickQuitter()).getByRole("button", { name: "Quitter" }));
    const dlg = await screen.findByText(/elle sera perdue pour le groupe/).then(() => screen.getByRole("alertdialog"));
    expect(within(dlg).getByText("Ta dernière partie n'est pas encore partie")).toBeTruthy();
    expect(services.hearthCalls).toEqual([{ kind: "Leave", args: ["g10"] }]);
    expect(s.navigate).not.toHaveBeenCalled();
    fireEvent.click(within(dlg).getByRole("button", { name: "Quitter quand même" }));
    await waitFor(() => expect(services.hearthCalls).toEqual([{ kind: "Leave", args: ["g10"] }, { kind: "Leave", args: ["g10", true] }]));
    await waitFor(() => expect(s.navigate).toHaveBeenCalledWith("main"));
  });
  it("Quitter alors que ma dernière partie n'est pas partie, puis Annuler : le monde reste", async () => {
    const { services, s } = twoMembers("g11", async () => { throw new HearthLeaveError("outbox_pending"); });
    fireEvent.click(within(await clickQuitter()).getByRole("button", { name: "Quitter" }));
    const dlg = await screen.findByText(/elle sera perdue pour le groupe/).then(() => screen.getByRole("alertdialog"));
    fireEvent.click(within(dlg).getByRole("button", { name: "Annuler" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(services.hearthCalls).toEqual([{ kind: "Leave", args: ["g11"] }]);
    expect(s.navigate).not.toHaveBeenCalled();
  });
  it("Quitter quand même, puis personne n'est joignable : on retombe sur la confirmation de suppression avec la partie perdue", async () => {
    const services = createFakeServices({ tickMs: 0 });
    services.seedHearth({ id: "g12", name: "Les copains" }, { members: [{ ...me }, { ...noor }], settings: { keep_background: false, disk_bytes: 1, outbox_pending: 2, outbox_failed: null, instance_name: "x" } });
    services.hearthLeave = async (gid, force) => {
      services.hearthCalls.push({ kind: "Leave", args: force ? [gid, true] : [gid] });
      throw new HearthLeaveError(force ? "unreachable" : "outbox_pending");
    };
    const s = shell(services, { id: "g12" });
    render(<ShellContext.Provider value={s.value}><Hearth /></ShellContext.Provider>);
    fireEvent.click(within(await clickQuitter()).getByRole("button", { name: "Quitter" }));
    fireEvent.click(within(await screen.findByText(/elle sera perdue pour le groupe/).then(() => screen.getByRole("alertdialog"))).getByRole("button", { name: "Quitter quand même" }));
    const dlg = await screen.findByText(/ne leur sera pas annoncé/).then(() => screen.getByRole("alertdialog"));
    expect(within(dlg).getByText(/2 parties n'ont pas été envoyées et seront perdues/)).toBeTruthy();
    expect(services.hearthCalls).toEqual([{ kind: "Leave", args: ["g12"] }, { kind: "Leave", args: ["g12", true] }]);
    expect(s.navigate).not.toHaveBeenCalled();
  });
  it("Quitter quand personne n'est joignable, puis Annuler : le monde reste", async () => {
    const { services, s } = twoMembers("g8", async () => { throw new HearthLeaveError("unreachable"); });
    fireEvent.click(within(await clickQuitter()).getByRole("button", { name: "Quitter" }));
    const dlg = await screen.findByText(/ne leur sera pas annoncé/).then(() => screen.getByRole("alertdialog"));
    fireEvent.click(within(dlg).getByRole("button", { name: "Annuler" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(services.hearthCalls).toEqual([{ kind: "Leave", args: ["g8"] }]);
    expect(s.navigate).not.toHaveBeenCalled();
  });
  it.each([
    ["erreur à code « other »", () => new HearthLeaveError("other", "Trop de propositions en attente.")],
    ["erreur ordinaire", () => new Error("Trop de propositions en attente.")],
    ["chaîne brute", () => "Trop de propositions en attente."],
  ])("Quitter échoue pour une autre raison (%s) : l'erreur est affichée, rien n'est supprimé, pas de retour à l'accueil", async (_n, mk) => {
    const { services, s } = twoMembers("g9", async () => { throw mk(); });
    fireEvent.click(within(await clickQuitter()).getByRole("button", { name: "Quitter" }));
    expect(await screen.findByText("Trop de propositions en attente.")).toBeTruthy();
    expect(services.hearthCalls).toEqual([{ kind: "Leave", args: ["g9"] }]);
    expect(s.navigate).not.toHaveBeenCalled();
    expect(screen.getByRole("alertdialog")).toBeTruthy();
  });
  it("Quitter : propose d'exporter le monde d'abord, sans changer l'action de la boîte (#101)", async () => {
    const { services, s } = twoMembers("g11");
    const dlg = await clickQuitter();
    expect(within(dlg).getByText(/Tu peux d'abord exporter le monde en solo/)).toBeTruthy();
    fireEvent.click(within(dlg).getByRole("button", { name: "Exporter en monde solo" }));
    await within(dlg).findByText(/Monde exporté : « Les copains \(export du groupe\) »/);
    expect(within(dlg).queryByRole("button", { name: "Exporter en monde solo" })).toBeNull();
    expect(services.hearthCalls).toEqual([{ kind: "ExportSolo", args: ["g11"] }]);
    expect(s.navigate).not.toHaveBeenCalled();
    fireEvent.click(within(dlg).getByRole("button", { name: "Quitter" }));
    await waitFor(() => expect(services.hearthCalls.map((c) => c.kind)).toEqual(["ExportSolo", "Leave"]));
  });
  it("Supprimer de ce PC (dernier membre) : l'export reste proposé, et une erreur d'export s'affiche sans bloquer la suppression (#101)", async () => {
    const services = createFakeServices({ tickMs: 0 });
    services.seedHearth({ id: "g12", name: "Les copains" }, { members: [{ ...me }] });
    services.hearthExportSolo = async () => { throw new Error("Disque plein."); };
    const s = shell(services, { id: "g12" });
    render(<ShellContext.Provider value={s.value}><Hearth /></ShellContext.Provider>);
    const dlg = await clickQuitter();
    fireEvent.click(within(dlg).getByRole("button", { name: "Exporter en monde solo" }));
    await within(dlg).findByText("Disque plein.");
    fireEvent.click(within(dlg).getByRole("button", { name: "Supprimer le monde" }));
    await waitFor(() => expect(services.hearthCalls).toEqual([{ kind: "Forget", args: ["g12"] }]));
  });
  it("Quitter sans instance liée : pas d'export proposé (#101)", async () => {
    const services = createFakeServices({ tickMs: 0 });
    services.seedHearth({ id: "g13", name: "Les copains", instance_id: null, can_host: false, state: "pack_missing" }, { members: [{ ...me }, { ...noor }] });
    const s = shell(services, { id: "g13" });
    render(<ShellContext.Provider value={s.value}><Hearth /></ShellContext.Provider>);
    const dlg = await clickQuitter();
    expect(within(dlg).queryByText(/exporter le monde/)).toBeNull();
  });
});
