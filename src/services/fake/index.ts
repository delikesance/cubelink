// Faux service en mémoire (navigateur, tests) : même interface que le vrai, plus des commandes de test.
import type { Services } from "../types";
import { createFakeContext } from "./context";
import type { FakeControls, FakeOptions } from "./options";
import { authService } from "./authService";
import { instancesService } from "./instancesService";
import { friendsService } from "./friendsService";
import { hearthService } from "./hearthService";
import { joinRequestsService } from "./joinRequestsService";
import { transferService } from "./transferService";
import { settingsBrowseService } from "./settingsBrowseService";
import { modsService } from "./modsService";
import { pickersService } from "./pickersService";
import { updatesService } from "./updatesService";
import { stageService } from "./stageService";

export { FAKE_IDENTITY_KEY, WRONG_PASSPHRASE, FAKE_MANIFEST_HASH } from "./options";
export type { FakeControls, FakeOptions } from "./options";

export function createFakeServices(opts: FakeOptions = {}): Services & FakeControls {
  const c = createFakeContext(opts);
  return {
    ...authService(c),
    ...instancesService(c),
    ...friendsService(c),
    ...hearthService(c),
    ...joinRequestsService(c),
    ...transferService(c),
    ...settingsBrowseService(c),
    ...modsService(c),
    ...pickersService(c),
    ...updatesService(c),
    ...stageService(c),
  };
}
