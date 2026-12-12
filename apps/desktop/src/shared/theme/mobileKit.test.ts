import { describe, expect, it } from "vitest";

import { EXPERIENCE_IDS } from "./experiences";
import { DEFAULT_MOBILE_MOTION, compositorOnly } from "./mobileKit";
import { getThemePack } from "./packRegistry";

describe("mobile kits", () => {
  it("the generic motion animates only transform and opacity", () => {
    for (const keyframes of [DEFAULT_MOBILE_MOTION.push, DEFAULT_MOBILE_MOTION.pop, DEFAULT_MOBILE_MOTION.tab]) {
      expect(compositorOnly(keyframes)).toBe(true);
    }
  });

  it("refuses layout and paint properties", () => {
    expect(compositorOnly([{ left: "0px" }, { left: "10px" }])).toBe(false);
    expect(compositorOnly([{ clipPath: "circle(0)", opacity: 0, offset: 0.4 }])).toBe(false);
  });

  // A kit's first import transforms its look's art modules; a loaded machine needs more than 5 s.
  const KIT_IMPORT_TIMEOUT_MS = 30_000;

  for (const id of EXPERIENCE_IDS) {
    it(`${id}: switching Spaces never paints a thumbnail or cached backdrop`, async () => {
      const play = (await getThemePack(id).mobile?.())?.spaceSwitch;
      if (id === "terminal") {
        expect(play).toBeUndefined();
        return;
      }
      const tags: string[] = [];
      const doc = {
        defaultView: { innerWidth: 390, innerHeight: 844, devicePixelRatio: 3 },
        createElement(tag: string) {
          tags.push(tag);
          return {
            style: {}, dataset: {}, append() {},
            animate: () => ({ finished: Promise.resolve() }),
          };
        },
      };
      const layer = { ownerDocument: doc, classList: { add() {} }, append() {} } as unknown as HTMLElement;
      const run = play!({ layer, to: { label: "Test Space" }, origin: null, arrived: Promise.resolve() });
      await run.done;
      expect(tags).not.toContain("img");
      expect(tags).not.toContain("canvas");
      expect(tags).toContain("div");
    }, KIT_IMPORT_TIMEOUT_MS);

    it(`${id}: its kit's motion stays on the compositor and short, its fonts name a bundled face`, async () => {
      const kit = (await getThemePack(id).mobile?.()) ?? {};
      for (const key of ["push", "pop", "tab", "sheet"] as const) {
        const keyframes = kit.motion?.[key];
        if (keyframes !== undefined) expect(compositorOnly(keyframes), `${id} ${key}`).toBe(true);
      }
      for (const [name, value] of Object.entries(kit.fonts ?? {})) {
        expect(name.startsWith("--"), name).toBe(true);
        expect(['"Hub Bahnschrift"', '"Monda"', '"Inter"', '"Fira Code"'].some(face => value.includes(face)), `${id} ${name}`).toBe(true);
      }
      if (kit.motion?.durations !== undefined) {
        for (const duration of Object.values(kit.motion.durations)) expect(duration).toBeLessThanOrEqual(400);
      }
    }, KIT_IMPORT_TIMEOUT_MS);
  }
});
