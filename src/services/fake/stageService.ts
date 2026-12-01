// Zone de jeu intégrée simulée.
import type { FakeContext } from "./context";
import type { FakeControls } from "./options";
import type { Services, StageFallback } from "../types";

type Keys =
  | "stageSupported" | "stageRetry" | "stageState" | "stageView" | "stagePanel" | "stageLayout" | "setFullscreen"
  | "onStageState" | "onStageFallback" | "onStageFullscreen" | "emitStageState" | "emitStageFallback"
  | "emitStageFullscreen" | "stageCalls";

export function stageService(c: FakeContext): Pick<Services & FakeControls, Keys> {
  const { opts, box, listeners, stageCalls, setStage, sub, emit } = c;

  return {
    stageSupported: async () => opts.stageSupported === true,
    stageRetry: async () => { stageCalls.push({ cmd: "retry" }); return opts.stageSupported === true; },
    stageState: async () => ({ ...box.stageSt }),
    stageView: async (game) => { stageCalls.push({ cmd: "view", arg: game }); if (box.stageSt.attached) setStage({ game }); },
    stagePanel: async (open) => { stageCalls.push({ cmd: "panel", arg: open }); if (box.stageSt.attached) setStage({ panel: open }); },
    stageLayout: async (l) => { stageCalls.push({ cmd: "layout", arg: { ...l } }); },
    setFullscreen: async (on) => { stageCalls.push({ cmd: "fullscreen", arg: on }); },
    onStageState: (cb) => sub(listeners.stage, cb),
    onStageFallback: (cb) => sub(listeners.stageFallback, cb),
    onStageFullscreen: (cb) => sub(listeners.stageFullscreen, cb),
    emitStageState: (patch) => setStage(patch),
    emitStageFallback: (f) => emit(listeners.stageFallback, f as StageFallback),
    emitStageFullscreen: (on) => emit(listeners.stageFullscreen, on),
    stageCalls,
  };
}
