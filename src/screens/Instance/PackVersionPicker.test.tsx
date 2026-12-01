import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { createFakeServices } from "../../services/fake";
import type { Instance, ModpackVersion } from "../../services";
import { PackUpdate } from "./PackUpdate";

afterEach(cleanup);

const v = (version_id: string, version_number: string, published: string, extra: Partial<ModpackVersion> = {}): ModpackVersion =>
  ({ version_id, name: `Aeronautics ${version_number}`, version_number, published, channel: "release", installed: false, ...extra });
const VERSIONS: ModpackVersion[] = [
  v("v3", "1.5.0-beta", "2026-05-01T00:00:00Z", { channel: "beta" }),
  v("v2", "1.4.2", "2026-04-01T00:00:00Z", { installed: true }),
  v("v1", "1.4.0", "2026-02-01T00:00:00Z"),
];

function setup(opts: { versions?: ModpackVersion[] | "offline"; locked?: boolean } = {}) {
  const services = createFakeServices({ tickMs: 0, requestCount: 0 });
  const inst = { id: "inst-aeronautics", pack: { source: "modrinth", project_id: "P", version_id: "v2" } } as Instance;
  services.setPackUpdate(inst.id, null);
  services.setPackVersions(inst.id, opts.versions ?? VERSIONS);
  const onChanged = vi.fn();
  const versionsCalled = vi.spyOn(services, "modpackVersions");
  render(<PackUpdate services={services} inst={inst} locked={opts.locked ?? false} onChanged={onChanged} />);
  return { services, onChanged, versionsCalled };
}

const picker = () => screen.findByRole("combobox", { name: "Version du modpack" });
async function choose(label: string) {
  fireEvent.click(await picker());
  fireEvent.click(screen.getByRole("option", { name: label }));
}

describe("menu des versions du modpack", () => {
  it("liste les versions, la version installée est sélectionnée et marquée, rien à appliquer", async () => {
    setup();
    const select = await picker();
    expect(select.textContent).toBe("1.4.2 · installée");
    fireEvent.click(select);
    expect(screen.getAllByRole("option").map((o) => o.textContent)).toEqual(["1.5.0-beta · bêta", "1.4.2 · installée", "1.4.0"]);
    expect((screen.getByRole("button", { name: "Version installée" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("revenir à une version plus ancienne : applique cette version et l'annonce", async () => {
    const { services, onChanged } = setup();
    await choose("1.4.0");
    fireEvent.click(screen.getByRole("button", { name: "Revenir à cette version" }));
    expect(await screen.findByText("Version du modpack changée")).toBeTruthy();
    expect(services.packUpdateCalls).toEqual([{ kind: "apply", args: ["inst-aeronautics", "v1"] }]);
    expect(screen.getByText("Aeronautics 1.4.0")).toBeTruthy();
    expect(onChanged).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("button", { name: "Annuler le changement de version" })).toBeTruthy();
    // Le menu revient avec la nouvelle version installée : impossible de relancer la même.
    const select = await picker();
    expect(select.textContent).toBe("1.4.0 · installée");
    expect((screen.getByRole("button", { name: "Version installée" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("version installée absente de la liste : la plus récente est choisie, sens inconnu", async () => {
    const { services } = setup({ versions: VERSIONS.map((x) => ({ ...x, installed: false })) });
    expect((await picker()).textContent).toBe("1.5.0-beta · bêta");
    fireEvent.click(screen.getByRole("button", { name: "Choisir cette version" }));
    expect(await screen.findByText("Version du modpack changée")).toBeTruthy();
    expect(services.packUpdateCalls).toEqual([{ kind: "apply", args: ["inst-aeronautics", "v3"] }]);
  });

  it("passer à une version plus récente, même une pré-version", async () => {
    const { services } = setup();
    await choose("1.5.0-beta · bêta");
    fireEvent.click(screen.getByRole("button", { name: "Passer à cette version" }));
    expect(await screen.findByText("Modpack mis à jour")).toBeTruthy();
    expect(services.packUpdateCalls).toEqual([{ kind: "apply", args: ["inst-aeronautics", "v3"] }]);
  });

  it("jeu en cours : le changement est désactivé avec explication", async () => {
    setup({ locked: true });
    await choose("1.4.0");
    expect((screen.getByRole("button", { name: "Revenir à cette version" }) as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByText("Ferme le jeu pour changer de version.")).toBeTruthy();
  });

  it("aucun menu avec une seule version, sans version ou hors ligne", async () => {
    for (const versions of [[v("v2", "1.4.2", "2026-04-01T00:00:00Z", { installed: true })], [], "offline" as const]) {
      const { versionsCalled } = setup({ versions });
      await waitFor(() => expect(versionsCalled).toHaveBeenCalled());
      await new Promise((r) => setTimeout(r, 0));
      expect(screen.queryByRole("combobox", { name: "Version du modpack" })).toBeNull();
      cleanup();
    }
  });
});
