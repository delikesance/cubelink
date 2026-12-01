// Plan et transfert de rejoindre simulés.
import type { FakeContext } from "./context";
import type { FakeControls } from "./options";
import type { Services } from "../types";
import { FAKE_MANIFEST_HASH } from "./options";

type Keys =
  | "joinPlan" | "joinPlay" | "joinStart" | "joinPause" | "joinResume" | "joinCancel" | "onTransferProgress"
  | "onTransferErrorDetails";

export function transferService(c: FakeContext): Pick<Services & FakeControls, Keys> {
  const { box, friends, listeners, sub, emit, progress, stopTimer, startTimer, makeJoinPlan } = c;

  return {
    joinPlan: async (pk) => makeJoinPlan(pk),
    joinPlay: async () => {},
    // Comme le backend : refuse un autre manifeste, et des mods inconnus sans la case de confiance.
    joinStart: async (pk, manifestHash, acceptUnknown) => {
      if (manifestHash !== FAKE_MANIFEST_HASH) throw new Error("La partie de ton ami a changé depuis l'affichage du plan : vérifie le nouveau plan avant de rejoindre.");
      const friendTrusted = friends.find((x) => x.friend.public_key === pk)?.friend.trust === "always";
      if (!acceptUnknown && !friendTrusted) throw new Error("Des mods inconnus ou non vérifiés demandent ton accord : ouvre « Rejoindre » dans Cubelink pour les voir et les accepter.");
      box.step = 0;
      emit(listeners.transfer, progress("preparing"));
      startTimer();
    },
    joinPause: async () => { stopTimer(); emit(listeners.transfer, progress("paused")); },
    joinResume: async () => { emit(listeners.transfer, progress("receiving")); startTimer(); },
    joinCancel: async () => { stopTimer(); box.step = 0; emit(listeners.transfer, progress("failed")); },

    onTransferProgress: (cb) => sub(listeners.transfer, cb),
    onTransferErrorDetails: () => () => {},
  };
}
