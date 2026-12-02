import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { ShellContext } from "../../app/context";
import { createFakeServices } from "../../services/fake";
import Hearth from "./index";
import { shell, page, withBlocker } from "./hearthRender";

afterEach(cleanup);

describe("Page du serveur : membres, historique, réglages", () => {
  it("Membres : ma tête vient de mon compte actif, jamais du libellé « Toi » (un autre joueur porte ce pseudo)", async () => {
    const services = createFakeServices({ tickMs: 0 });
    const byName = vi.fn(async () => null);
    const byUuid = vi.fn(async () => null);
    services.skinHeadByName = byName;
    services.authSkinHead = byUuid;
    const acc = await services.authAccounts();
    const active = acc.accounts.find((a) => a.id === acc.active);
    services.seedHearth({ id: "g2", name: "Les copains" }, {
      members: [{ public_key: "me", name: "Toi", online: true, is_me: true, is_creator: true, sync: "ok", version: 1, unseen_days: null }],
    });
    const s = shell(services, { id: "g2" });
    render(<ShellContext.Provider value={s.value}><Hearth /></ShellContext.Provider>);
    await screen.findByText(/Toi \(toi\)/);
    await new Promise((r) => setTimeout(r, 50));
    expect(byName).not.toHaveBeenCalledWith("Toi");
    if (active?.kind === "online") expect(byUuid).toHaveBeenCalledWith(active.uuid);
  });
  it("Membres : bannière « n'est pas revenu depuis N jours » et vote par majorité", async () => {
    const { services, pk } = await withBlocker();
    await screen.findByText("Noor avait la version la plus récente et n'est pas revenu depuis 9 jours.");
    fireEvent.click(screen.getByRole("button", { name: "Continuer sans Noor" }));
    await waitFor(() => expect(services.hearthCalls).toEqual([{ kind: "ContinueWithout", args: ["g1", pk] }]));
    const list = await screen.findByRole("region", { name: "Décisions du groupe" });
    expect(within(list).getByText("Continuer sans Noor")).toBeTruthy();
    expect(within(list).getByText("Tu as voté")).toBeTruthy();
  });
  it("Membres : état de synchro, retrait confirmé", async () => {
    const { services, pk } = await withBlocker();
    await screen.findByText(/Pas vu depuis 9 jours/);
    fireEvent.click(screen.getByRole("button", { name: "Retirer Noor" }));
    const dlg = await screen.findByRole("alertdialog", { name: "Retirer Noor ?" });
    fireEvent.click(within(dlg).getByRole("button", { name: "Retirer" }));
    await waitFor(() => expect(services.hearthCalls).toEqual([{ kind: "RemoveMember", args: ["g1", pk] }]));
    await waitFor(() => expect(screen.queryByRole("button", { name: "Retirer Noor" })).toBeNull());
  });
  it("Membres : ajouter un ami du réseau", async () => {
    const { services } = page({ id: "g1" }, { id: "g1", name: "Les copains" }, {
      members: [{ public_key: "me", name: "Moi", online: true, is_me: true, is_creator: true, sync: "ok", version: 1, unseen_days: null }],
    });
    fireEvent.click(await screen.findByRole("button", { name: "Ajouter au groupe" }));
    await waitFor(() => expect(services.hearthCalls.map((c) => c.kind)).toEqual(["AddMember"]));
    await screen.findByText(/Alex/);
  });
  it("Historique : Restaurer demande confirmation puis ajoute une version", async () => {
    const { services } = page({ id: "g1" }, { id: "g1", name: "Les copains" });
    services.setHearthDetail("g1", {
      versions: [
        { id: "v3", number: 3, kind: "session", author: "k", author_name: "Alex", created_at: 1_760_000_100, played_secs: 3600, total_size: 400_000_000, is_head: true, side_branch: false, available: true },
        { id: "v2", number: 2, kind: "checkpoint", author: "k", author_name: "Noor", created_at: 1_760_000_000, played_secs: 900, total_size: 390_000_000, is_head: false, side_branch: false, available: true },
      ],
    });
    fireEvent.click(await screen.findByRole("tab", { name: "Historique" }));
    expect(await screen.findByText(/Version 3 · Partie · actuelle/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Restaurer la version 3" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Restaurer la version 2" }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Restaurer" }));
    await waitFor(() => expect(services.hearthCalls).toEqual([{ kind: "Restore", args: ["g1", "v2"] }]));
    await screen.findByText(/Version 4 · Restauration · actuelle/);
  });
  it("Historique : une version dont le contenu est libéré n'a pas de bouton Restaurer (#96)", async () => {
    const { services } = page({ id: "g1" }, { id: "g1", name: "Les copains" });
    services.setHearthDetail("g1", {
      versions: [
        { id: "v3", number: 3, kind: "session", author: "k", author_name: "Alex", created_at: 1_760_000_100, played_secs: 3600, total_size: 400_000_000, is_head: true, side_branch: false, available: true },
        { id: "v2", number: 2, kind: "checkpoint", author: "k", author_name: "Noor", created_at: 1_760_000_000, played_secs: 900, total_size: 390_000_000, is_head: false, side_branch: false, available: true },
        { id: "v1", number: 1, kind: "session", author: "k", author_name: "Noor", created_at: 1_750_000_000, played_secs: 900, total_size: 380_000_000, is_head: false, side_branch: false, available: false },
      ],
    });
    fireEvent.click(await screen.findByRole("tab", { name: "Historique" }));
    expect(await screen.findByRole("button", { name: "Restaurer la version 2" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Restaurer la version 1" })).toBeNull();
    expect(screen.getAllByText(/contenu libéré de ce PC/)).toHaveLength(1);
  });
  const threeVersions = [
    { id: "v3", number: 3, kind: "session", author: "k", author_name: "Alex", created_at: 1_760_000_100, played_secs: 3600, total_size: 400_000_000, is_head: true, side_branch: false, available: true },
    { id: "v2", number: 2, kind: "checkpoint", author: "k", author_name: "Noor", created_at: 1_760_000_000, played_secs: 900, total_size: 390_000_000, is_head: false, side_branch: false, available: true },
    { id: "v1", number: 1, kind: "session", author: "k", author_name: "Noor", created_at: 1_750_000_000, played_secs: 900, total_size: 380_000_000, is_head: false, side_branch: false, available: false },
  ] as const;
  it("Historique : Exporter une version complète écrit un monde solo sans rien changer au groupe (#101)", async () => {
    const { services } = page({ id: "g1" }, { id: "g1", name: "Les copains" });
    services.setHearthDetail("g1", { versions: [...threeVersions] });
    fireEvent.click(await screen.findByRole("tab", { name: "Historique" }));
    fireEvent.click(await screen.findByRole("button", { name: "Exporter la version 2 en monde solo" }));
    // Le détail injecté peut arriver après le premier rendu (sous charge) : on attend qu'il soit affiché.
    await waitFor(() => expect(screen.queryByRole("button", { name: "Exporter la version 1 en monde solo" })).toBeNull());
    await screen.findByText(/Monde exporté : « Les copains \(export du groupe\) » \(version 2\), dans les mondes de Create: Aeronautics/);
    fireEvent.click(screen.getByRole("button", { name: "Exporter la version 3 en monde solo" }));
    await screen.findByText(/« Les copains \(export du groupe\) 2 » \(version 3\)/);
    expect(services.hearthCalls).toEqual([{ kind: "ExportSolo", args: ["g1", "v2"] }, { kind: "ExportSolo", args: ["g1", "v3"] }]);
    expect(screen.getByText(/Version 3 · Partie · actuelle/)).toBeTruthy();
  });
  it("Réglages : Exporter en monde solo prend la dernière version, et dit quand c'est la dernière complète (#101)", async () => {
    const { services } = page({ id: "g1" }, { id: "g1", name: "Les copains" });
    services.setHearthDetail("g1", { versions: threeVersions.map((v) => ({ ...v, available: v.number === 2 })) });
    fireEvent.click(await screen.findByRole("tab", { name: "Réglages" }));
    fireEvent.click(await screen.findByRole("button", { name: "Exporter en monde solo" }));
    const msg = await screen.findByText(/Monde exporté : « Les copains \(export du groupe\) » \(version 2\)/);
    expect(msg.textContent).toMatch(/La dernière version n'est pas complète sur ce PC : c'est la version 2, la dernière complète/);
    expect(services.hearthCalls).toEqual([{ kind: "ExportSolo", args: ["g1"] }]);
  });
  it("Réglages : sans instance liée, l'export est désactivé et dit pourquoi (#101)", async () => {
    page({ id: "g1" }, { id: "g1", name: "Les copains", instance_id: null, can_host: false, state: "pack_missing" });
    fireEvent.click(await screen.findByRole("tab", { name: "Réglages" }));
    expect((await screen.findByRole("button", { name: "Exporter en monde solo" }) as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByText(/Choisis d'abord l'instance de ce groupe/)).toBeTruthy();
  });
  it("Historique : Jouer depuis cette version explique la fourche, demande confirmation, puis lance (#101)", async () => {
    const { services } = page({ id: "g1" }, { id: "g1", name: "Les copains" });
    services.setHearthEula(true);
    services.setHearthDetail("g1", { versions: [...threeVersions] });
    fireEvent.click(await screen.findByRole("tab", { name: "Historique" }));
    expect(screen.queryByRole("button", { name: "Jouer depuis la version 1" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Jouer depuis la version 3" })).toBeNull();
    fireEvent.click(await screen.findByRole("button", { name: "Jouer depuis la version 2" }));
    const dlg = await screen.findByRole("alertdialog");
    expect(within(dlg).getByText(/deux versions du monde/)).toBeTruthy();
    fireEvent.click(within(dlg).getByRole("button", { name: "Annuler" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(services.hearthCalls).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Jouer depuis la version 2" }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Jouer depuis cette version" }));
    await waitFor(() => expect(services.hearthCalls).toEqual([{ kind: "PlayFromVersion", args: ["g1", "v2"] }]));
  });
  it("Historique : Jouer depuis cette version est masqué pendant une partie, sans instance ou avec une fourche (#101)", async () => {
    const { services } = page({ id: "g1" }, { id: "g1", name: "Les copains", state: "hosted" });
    services.setHearthDetail("g1", { versions: [...threeVersions] });
    fireEvent.click(await screen.findByRole("tab", { name: "Historique" }));
    expect(await screen.findByRole("button", { name: "Exporter la version 2 en monde solo" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Jouer depuis la version 2" })).toBeNull();
  });
  it("Réglages : garder le serveur, proposer la mise à jour du modpack (pas de bouton Quitter ici)", async () => {
    const { services, navigate } = page({ id: "g1" }, { id: "g1", name: "Les copains" });
    fireEvent.click(await screen.findByRole("tab", { name: "Réglages" }));
    fireEvent.click(await screen.findByRole("checkbox", { name: /Garder le serveur ouvert/ }));
    await waitFor(() => expect(services.hearthCalls[0]).toEqual({ kind: "SetBackground", args: ["g1", true] }));
    expect(screen.getByText(/Place prise sur ce disque : 380 Mo/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Proposer la mise à jour au groupe" }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Proposer au groupe" }));
    await waitFor(() => expect(services.hearthCalls[1]).toEqual({ kind: "PackUpdate", args: ["g1", "inst-aeronautics"] }));
    // un seul « Quitter » sur la page : celui de ma ligne dans Membres, pas de doublon dans Réglages
    expect(screen.queryByRole("button", { name: /^Quitter/ })).toBeNull();
    expect(navigate).not.toHaveBeenCalled();
  });
  it("Réglages : une partie refusée par les amis (#99) est expliquée au lieu du simple compteur", async () => {
    page({ id: "g20" }, { id: "g20", name: "Les copains" }, { settings: { keep_background: false, disk_bytes: 1, outbox_pending: 1, outbox_failed: "Ta dernière partie (2,5 Go) n'a pas été envoyée : elle est beaucoup plus grosse que la précédente.", instance_name: "x" } });
    fireEvent.click(await screen.findByRole("tab", { name: "Réglages" }));
    expect(await screen.findByText(/Ta dernière partie \(2,5 Go\) n'a pas été envoyée/)).toBeTruthy();
    expect(screen.queryByText(/attend d'être envoyée/)).toBeNull();
  });
  it("deux versions : choisir celle à garder résout la fourche", async () => {
    const { services } = page({ id: "g1" }, { id: "g1", name: "Les copains", state: "fork" }, {
      fork: [
        { version_id: "va", number: 4, author_name: "Alex", created_at: 1_760_000_000, played_secs: 3600, total_size: 400_000_000 },
        { version_id: "vb", number: 4, author_name: "Noor", created_at: 1_760_000_050, played_secs: 1800, total_size: 395_000_000 },
      ],
    });
    await screen.findByRole("heading", { name: "Deux versions du monde existent" });
    fireEvent.click(screen.getByRole("button", { name: "Garder la version de Noor" }));
    await waitFor(() => expect(services.hearthCalls).toEqual([{ kind: "ResolveFork", args: ["g1", "vb"] }]));
    await waitFor(() => expect(screen.queryByRole("heading", { name: "Deux versions du monde existent" })).toBeNull());
  });
});
