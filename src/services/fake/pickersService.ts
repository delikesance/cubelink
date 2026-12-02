// Sélecteurs de fichiers, glisser-déposer et sauvegarde d'identité simulés.
import type { FakeContext } from "./context";
import type { FakeControls } from "./options";
import type { Services } from "../types";
import { FAKE_IDENTITY_KEY, WRONG_PASSPHRASE } from "./options";

type Keys =
  | "pickFiles" | "setPickedFiles" | "pickSavePath" | "setSavePath" | "identityCalls" | "identityExport"
  | "identityImport" | "identityRestart" | "pickFolder" | "setPickedFolder" | "dropFiles" | "onFilesDropped";

export function pickersService(c: FakeContext): Pick<Services & FakeControls, Keys> {
  const { box, identityCalls, listeners, sub, emit } = c;

  return {
    pickFiles: async ({ extensions, multiple }) => {
      const ok = box.picked.filter((p) => extensions.some((e) => p.toLowerCase().endsWith(`.${e.toLowerCase()}`)));
      return multiple ? ok : ok.slice(0, 1);
    },
    setPickedFiles: (paths) => { box.picked = paths; },
    pickSavePath: async ({ defaultName }) => (box.savePath === undefined ? `/fictif/${defaultName}` : box.savePath),
    setSavePath: (path) => { box.savePath = path; },
    identityCalls,
    identityExport: async (path, passphrase) => {
      identityCalls.push({ kind: "export", path, passphrase });
      if ([...passphrase].length < 8) throw new Error("La phrase de passe est trop courte : 8 caractères au minimum.");
      return FAKE_IDENTITY_KEY;
    },
    identityImport: async (path, passphrase) => {
      identityCalls.push({ kind: "import", path, passphrase });
      if (passphrase === WRONG_PASSPHRASE) throw new Error("Phrase de passe incorrecte, ou fichier abîmé.");
      box.identityStaged = true;
      return FAKE_IDENTITY_KEY;
    },
    identityRestart: async () => {
      if (!box.identityStaged) throw new Error("Aucune restauration en attente.");
      identityCalls.push({ kind: "restart" });
    },
    pickFolder: async () => box.pickedFolder,
    setPickedFolder: (path) => { box.pickedFolder = path; },
    dropFiles: (paths) => emit(listeners.drop, paths),
    onFilesDropped: (cb) => sub(listeners.drop, cb),

  };
}
