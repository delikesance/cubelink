// Montage de la page Rejoindre pour les tests : contexte du shell, progression poussée, démarrage du transfert.
import { vi } from "vitest";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { ShellContext, type ShellContextValue } from "../../app/context";
import { createFakeServices } from "../../services/fake";
import type { Services } from "../../services";
import type { TransferProgress } from "../../services/types";
import Join from "./index";

export function setup(over: Partial<Services> = {}, params: Record<string, string> = { friend: "pk-alex" }) {
  const services = { ...createFakeServices({ tickMs: 0 }), ...over };
  let cb: (p: TransferProgress) => void = () => {};
  services.onTransferProgress = (c) => { cb = c; return () => {}; };
  const navigate = vi.fn();
  const goBack = vi.fn();
  const value = { services, route: "join", params, navigate, goBack, canGoBack: false, setTitle: () => {} } as ShellContextValue;
  const ui = (v: ShellContextValue) => <ShellContext.Provider value={v}><Join /></ShellContext.Provider>;
  const { unmount, rerender } = render(ui(value));
  const emit = (p: TransferProgress) => act(() => cb(p));
  const setParams = (next: Record<string, string>) => rerender(ui({ ...value, params: next }));
  return { services, navigate, goBack, emit, unmount, setParams };
}

export const P = (o: Partial<TransferProgress> & { error?: string } = {}): TransferProgress => ({
  phase: "receiving", files_done: 12, files_total: 40, bytes_done: 340_000_000, bytes_total: 1_200_000_000,
  speed_bps: 8_000_000, ...o,
});

export async function startJoin() {
  await screen.findByText("mods/mod-maison.jar");
  fireEvent.click(screen.getByRole("checkbox", { name: /confiance/ }));
  fireEvent.click(screen.getByRole("button", { name: "Rejoindre et jouer" }));
  await screen.findByRole("progressbar");
}
