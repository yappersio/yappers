import { describe, expect, it } from "vitest";

import { RAPID_TRAVEL_MS, choosePortalVariant, reducePortalQueue, type VariantInput } from "./portalStore";

const base: VariantInput = {
  kind: "space",
  portals: "full",
  reducedMotion: false,
  hidden: false,
  sinceSettledMs: null,
  queued: false,
};

describe("choosePortalVariant (design-system 5.3.6)", () => {
  it("plays the full portal for a normal Space switch", () => {
    expect(choosePortalVariant(base)).toBe("full");
  });

  it("plays the quick portal for rapid travel, keyboard travel, the quick setting and queued requests", () => {
    expect(choosePortalVariant({ ...base, sinceSettledMs: RAPID_TRAVEL_MS - 1 })).toBe("quick");
    expect(choosePortalVariant({ ...base, sinceSettledMs: RAPID_TRAVEL_MS })).toBe("full");
    expect(choosePortalVariant({ ...base, kind: "space-quick" })).toBe("quick");
    expect(choosePortalVariant({ ...base, portals: "quick" })).toBe("quick");
    expect(choosePortalVariant({ ...base, queued: true })).toBe("quick");
  });

  it("plays the crossfade when portals are off or motion is reduced, for every kind", () => {
    for (const kind of ["space", "space-quick", "peer", "handoff"] as const) {
      expect(choosePortalVariant({ ...base, kind, portals: "off" })).toBe("crossfade");
      expect(choosePortalVariant({ ...base, kind, reducedMotion: true })).toBe("crossfade");
    }
  });

  it("switches instantly while the window is hidden", () => {
    expect(choosePortalVariant({ ...base, hidden: true, reducedMotion: true })).toBe("instant");
  });

  it("keeps the peer portal and the handoff full", () => {
    expect(choosePortalVariant({ ...base, kind: "peer", sinceSettledMs: 10 })).toBe("full");
    expect(choosePortalVariant({ ...base, kind: "handoff", portals: "quick" })).toBe("full");
  });
});

describe("reducePortalQueue (design-system 5.3.2)", () => {
  const job = (arrivalKey: string) => ({ arrivalKey });

  it("starts a request when nothing runs", () => {
    const a = job("a");
    const step = reducePortalQueue({ running: null, pending: null }, { type: "request", job: a });
    expect(step.start).toBe(a);
    expect(step.queue).toEqual({ running: a, pending: null });
  });

  it("keeps only the newest waiting request", () => {
    const a = job("a");
    const b = job("b");
    const c = job("c");
    const first = reducePortalQueue({ running: a, pending: null }, { type: "request", job: b });
    expect(first.start).toBeNull();
    expect(first.dropped).toEqual([]);
    const second = reducePortalQueue(first.queue, { type: "request", job: c });
    expect(second.dropped).toEqual([b]);
    expect(second.queue).toEqual({ running: a, pending: c });
  });

  it("drops a request for the running destination and the one waiting behind it", () => {
    const a = job("a");
    const b = job("b");
    const again = job("a");
    const step = reducePortalQueue({ running: a, pending: b }, { type: "request", job: again });
    expect(step.dropped).toEqual([b, again]);
    expect(step.queue).toEqual({ running: a, pending: null });
  });

  it("starts the waiting request at Settle", () => {
    const a = job("a");
    const b = job("b");
    const step = reducePortalQueue({ running: a, pending: b }, { type: "settled" });
    expect(step.start).toBe(b);
    expect(step.queue).toEqual({ running: b, pending: null });
    expect(reducePortalQueue(step.queue, { type: "settled" }).queue).toEqual({ running: null, pending: null });
  });
});
