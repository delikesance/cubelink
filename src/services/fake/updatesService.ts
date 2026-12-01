// Mise à jour du lanceur et état du tunnel simulés.
import type { FakeContext } from "./context";
import type { FakeControls } from "./options";
import type { Services } from "../types";

type Keys =
  | "emitUpdateState" | "emitTunnelState" | "setUpdateCheckResult" | "updateState" | "updateCheck" | "updateDownload"
  | "updateInstall" | "onUpdateState" | "onTunnelState";

export function updatesService(c: FakeContext): Pick<Services & FakeControls, Keys> {
  const { box, listeners, setUpdate, sub, emit } = c;

  return {
    emitUpdateState: (patch) => setUpdate(patch),
    emitTunnelState: (e) => emit(listeners.tunnel, { ...e }),
    setUpdateCheckResult: (patch) => { box.updateCheckPatch = patch; },
    updateState: async () => ({ ...box.updateSt }),
    updateCheck: async () => {
      setUpdate({ phase: "checking", message: null });
      await Promise.resolve();
      setUpdate({ last_checked: Math.floor(Date.now() / 1000), ...box.updateCheckPatch });
      return { ...box.updateSt };
    },
    updateDownload: async () => {
      if (box.updateSt.phase !== "available") throw new Error("Aucune mise à jour à télécharger.");
      setUpdate({ phase: "downloading", downloaded: 0, total: null });
      return { ...box.updateSt };
    },
    updateInstall: async () => {
      if (box.updateSt.phase !== "ready") throw new Error("Aucune mise à jour prête à installer.");
    },
    onUpdateState: (cb) => sub(listeners.update, cb),
    onTunnelState: (cb) => sub(listeners.tunnel, cb),

  };
}
