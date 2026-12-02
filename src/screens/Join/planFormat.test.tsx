import { afterEach, describe, expect, it } from "vitest";
import { cleanup } from "@testing-library/react";
import { ramHint } from "./planFormat";

afterEach(cleanup);

describe("ramHint", () => {
  const pack = (n: number) => Array.from({ length: n }, (_, i) => ({ path: `mods/m${i}.jar` })) as unknown as Parameters<typeof ramHint>[0];
  it("suit les seuils de la mémoire Automatique (100 et 250 mods)", () => {
    expect(ramHint(pack(99))).toBeUndefined();
    expect(ramHint(pack(100))).toMatch(/6 Go/);
    expect(ramHint(pack(249))).toMatch(/6 Go/);
    expect(ramHint(pack(250))).toMatch(/8 Go/);
  });
});
