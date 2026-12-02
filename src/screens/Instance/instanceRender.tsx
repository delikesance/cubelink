// Montage de la page d'un modpack pour les tests : contexte du shell, attente du titre, onglets, menu.
import { vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import { ShellContext, type ShellContextValue } from "../../app/context";
import { createFakeServices } from "../../services/fake";
import type { Services } from "../../services";
import InstancePage from "./index";

export const AERO = "Create: Aeronautics";

export function setup(over: Partial<Services> = {}, params: Record<string, string> = { id: "inst-aeronautics" }) {
  const services = { ...createFakeServices({ tickMs: 0, requestCount: 0 }), modsCheck: async () => ({ issues: [], checked: 0 }), ...over } as ReturnType<typeof createFakeServices> & Partial<Services>;
  const navigate = vi.fn();
  const value = { services, route: "instance", params, navigate, setTitle: () => {}, goBack: () => {}, canGoBack: true } as ShellContextValue;
  render(<ShellContext.Provider value={value}><InstancePage /></ShellContext.Provider>);
  return { services, navigate };
}

export const ready = () => screen.findByRole("heading", { level: 1, name: AERO });
export const tab = (name: string) => screen.getByRole("tab", { name });
export const openMenu = async () => {
  await ready();
  fireEvent.click(screen.getByRole("button", { name: `Actions de ${AERO}` }));
  return screen.findByRole("menu");
};
