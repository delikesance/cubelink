import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { createFakeServices } from "../../services/fake";
import type { ModEntry, Services } from "../../services";
import { PacksPanel } from "./PacksPanel";

afterEach(cleanup);

const ID = "inst-aeronautics";
const mod = (file: string): ModEntry => ({ file, enabled: true, size: 1, custom: false });

function setup(over: Partial<Services> = {}) {
  const services = { ...createFakeServices({ tickMs: 0, requestCount: 0 }), ...over } as ReturnType<typeof createFakeServices>;
  const onBrowse = vi.fn();
  render(<PacksPanel services={services} instanceId={ID} onBrowse={onBrowse} />);
  return { services, onBrowse };
}
const section = (name: string) => screen.getByRole("region", { name });

describe("Packs & shaders", () => {
  it("liste les packs de ressources et les shaders de l'instance", async () => {
    setup();
    expect(await within(section("Packs de ressources")).findByText("Faithful 64x.zip")).toBeTruthy();
    expect(await within(section("Shaders")).findByText("ComplementaryReimagined.zip")).toBeTruthy();
    expect(screen.getByText("Active-les en jeu : Options → Packs de ressources / Shaders.")).toBeTruthy();
  });

  it("affiche un message quand une section est vide", async () => {
    setup({ packsList: async (_id, kind) => (kind === "shader" ? [] : [{ file: "a.zip", size: 1, is_dir: false, custom: false }]) });
    expect(await within(section("Shaders")).findByText("Aucun shader.")).toBeTruthy();
  });

  it("Retirer appelle packsRemove avec le bon type et enlève la ligne", async () => {
    const { services } = setup();
    const spy = vi.spyOn(services, "packsRemove");
    fireEvent.click(await screen.findByRole("button", { name: "Retirer ComplementaryReimagined.zip" }));
    await waitFor(() => expect(screen.queryByText("ComplementaryReimagined.zip")).toBeNull());
    expect(spy).toHaveBeenCalledWith(ID, "shader", "ComplementaryReimagined.zip");
    expect(screen.getByText("Faithful 64x.zip")).toBeTruthy();
  });

  it("Ajouter un .zip : sélecteur filtré sur zip, puis packsAdd et ligne ajoutée", async () => {
    const { services } = setup();
    services.setPickedFiles(["C:\\packs\\Mon Shader.zip"]);
    const pick = vi.spyOn(services, "pickFiles");
    const add = vi.spyOn(services, "packsAdd");
    fireEvent.click(within(section("Shaders")).getByRole("button", { name: "Ajouter un .zip" }));
    expect(await within(section("Shaders")).findByText("Mon Shader.zip")).toBeTruthy();
    expect(pick).toHaveBeenCalledWith({ extensions: ["zip"], multiple: true });
    expect(add).toHaveBeenCalledWith(ID, "shader", "C:\\packs\\Mon Shader.zip");
    expect(within(section("Shaders")).getByText("Personnalisé")).toBeTruthy();
  });

  it("un échec d'ajout est signalé", async () => {
    const { services } = setup({ packsAdd: async () => { throw new Error("Pack déjà présent."); } });
    services.setPickedFiles(["C:\\x\\a.zip"]);
    fireEvent.click(within(section("Packs de ressources")).getByRole("button", { name: "Ajouter un .zip" }));
    expect((await screen.findByRole("alert")).textContent).toContain("a.zip");
  });

  it("note Iris présente sans Iris ni Oculus, avec bouton vers le catalogue des mods", async () => {
    const { onBrowse } = setup({ modsList: async () => [mod("sodium-1.0.jar")] });
    expect(await screen.findByText(/Les shaders demandent Iris \(ou Oculus\)/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Trouver Iris" }));
    expect(onBrowse).toHaveBeenCalledWith("mod");
  });

  it("un Iris désactivé ne compte pas : la note reste", async () => {
    setup({ modsList: async () => [{ ...mod("iris-1.7.jar.disabled"), enabled: false }] });
    expect(await screen.findByText(/Les shaders demandent Iris/)).toBeTruthy();
  });

  it("un dossier se retire en deux clics (confirmation), un .zip en un seul", async () => {
    const { services } = setup({ packsList: async (_id, kind) => (kind === "resourcepack" ? [{ file: "Mon pack", size: 0, is_dir: true, custom: false }] : []) });
    const spy = vi.spyOn(services, "packsRemove").mockResolvedValue(undefined);
    fireEvent.click(await screen.findByRole("button", { name: "Retirer Mon pack" }));
    expect(spy).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Confirmer le retrait du dossier Mon pack" }));
    await waitFor(() => expect(spy).toHaveBeenCalledWith(ID, "resourcepack", "Mon pack"));
  });

  it.each(["iris-1.7.jar", "Oculus-mc1.20.jar", "OptiFine_1.20.1_HD_U_I6.jar"])("pas de note avec %s", async (file) => {
    const modsList = vi.fn(async () => [mod(file)]);
    setup({ modsList });
    await waitFor(() => expect(modsList).toHaveBeenCalled());
    await screen.findByText("Faithful 64x.zip");
    expect(screen.queryByText(/Les shaders demandent Iris/)).toBeNull();
  });

  it("Parcourir ouvre le catalogue du bon type", async () => {
    const { onBrowse } = setup();
    fireEvent.click(within(section("Packs de ressources")).getByRole("button", { name: "Parcourir" }));
    expect(onBrowse).toHaveBeenLastCalledWith("resourcepack");
    fireEvent.click(within(section("Shaders")).getByRole("button", { name: "Parcourir" }));
    expect(onBrowse).toHaveBeenLastCalledWith("shader");
  });
});
