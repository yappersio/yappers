import { describe, expect, it } from "vitest";

import { isScopedRouteId, resolveScopedRouteSelection } from "./scopedRouteSelection";

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);

describe("isScopedRouteId", () => {
  it("accepts a 64-char lowercase-hex id", () => {
    expect(isScopedRouteId(SPACE_ID)).toBe(true);
  });

  it("rejects undefined, short, uppercase and non-hex values", () => {
    expect(isScopedRouteId(undefined)).toBe(false);
    expect(isScopedRouteId("a".repeat(63))).toBe(false);
    expect(isScopedRouteId("A".repeat(64))).toBe(false);
    expect(isScopedRouteId("g".repeat(64))).toBe(false);
    expect(isScopedRouteId("../../etc/passwd")).toBe(false);
    expect(isScopedRouteId("")).toBe(false);
  });
});

describe("resolveScopedRouteSelection", () => {
  it("resolves no params to none", () => {
    expect(resolveScopedRouteSelection({})).toEqual({ kind: "none" });
  });

  it("resolves a valid spaceId alone to a space selection", () => {
    expect(resolveScopedRouteSelection({ spaceId: SPACE_ID })).toEqual({
      kind: "space",
      spaceId: SPACE_ID,
    });
  });

  it("resolves a valid spaceId and channelId to a channel selection", () => {
    expect(
      resolveScopedRouteSelection({ spaceId: SPACE_ID, channelId: CHANNEL_ID }),
    ).toEqual({ kind: "channel", spaceId: SPACE_ID, channelId: CHANNEL_ID });
  });

  it("resolves a hostile spaceId to invalid rather than passing it through", () => {
    expect(
      resolveScopedRouteSelection({ spaceId: "<script>alert(1)</script>" }),
    ).toEqual({ kind: "invalid" });
  });

  it("resolves a well-formed spaceId with a hostile channelId to invalid", () => {
    expect(
      resolveScopedRouteSelection({ spaceId: SPACE_ID, channelId: "not-a-channel" }),
    ).toEqual({ kind: "invalid" });
  });
});
