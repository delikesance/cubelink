// Contexte complet du faux service : base, groupes Hearth et jeu simulé, passé à chaque module de commandes.
import { createCoreContext } from "./coreContext";
import { createGameContext } from "./gameContext";
import { createHearthContext } from "./hearthContext";
import type { FakeOptions } from "./options";

export function createFakeContext(opts: FakeOptions) {
  const core = createCoreContext(opts);
  return { ...core, ...createHearthContext(core), ...createGameContext(core) };
}
export type FakeContext = ReturnType<typeof createFakeContext>;
