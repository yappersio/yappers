import { describe, expect, it } from "vitest";

import {
  DELIVERY_TICK_STATES,
  directDeliveryTick,
  spaceDeliveryTick,
  tickHasDot,
  tickOffersRetry,
  type DirectDeliveryKind,
} from "./deliveryTickModel";

describe("spaceDeliveryTick", () => {
  it("shows no tick on another account's message", () => {
    expect(spaceDeliveryTick(null)).toBeNull();
  });

  it("maps the DTO's sent and delivered one to one", () => {
    expect(spaceDeliveryTick("sent")).toBe("sent");
    expect(spaceDeliveryTick("delivered")).toBe("delivered");
  });
});

describe("directDeliveryTick", () => {
  it.each<[DirectDeliveryKind, string | null]>([
    ["neutral", null],
    ["pending", "sending"],
    ["queued", "sent"],
    ["read", "delivered"],
    ["verified", "delivered"],
    ["failed", "failed"],
    ["degraded", "degraded"],
  ])("maps %s to %s", (kind, state) => {
    expect(directDeliveryTick(kind)).toBe(state);
  });
});

describe("honesty", () => {
  it("claims delivery only from delivery evidence", () => {
    const direct: DirectDeliveryKind[] = ["neutral", "pending", "queued", "verified", "failed", "degraded"];
    const delivered = direct.filter((kind) => directDeliveryTick(kind) === "delivered");
    expect(delivered).toEqual(["verified"]);
    expect([null, "sent" as const].map(spaceDeliveryTick)).not.toContain("delivered");
  });
});

describe("glyph details", () => {
  it("adds a dot only to queued and degraded", () => {
    expect(DELIVERY_TICK_STATES.filter(tickHasDot)).toEqual(["queued", "degraded"]);
  });

  it("offers Retry only when failed, unless the owner knows the eligibility", () => {
    expect(DELIVERY_TICK_STATES.filter((state) => tickOffersRetry(state))).toEqual(["failed"]);
    expect(tickOffersRetry("failed", false)).toBe(false);
    expect(tickOffersRetry("degraded", true)).toBe(true);
    expect(tickOffersRetry("queued", true)).toBe(true);
  });
});
