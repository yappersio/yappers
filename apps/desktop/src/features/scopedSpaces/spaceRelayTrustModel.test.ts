import { describe, expect, it } from "vitest";
import { spaceRelayTrustRow } from "./spaceRelayTrustModel";

describe("the Space relay trust row", () => {
  it("shows only for a Space whose relays are read and set", () => {
    expect(spaceRelayTrustRow(null, "private")).toEqual({ visible: false, hint: false });
    expect(spaceRelayTrustRow([], "private")).toEqual({ visible: false, hint: false });
    expect(spaceRelayTrustRow(["https://relay.example.org/"], "standard").visible).toBe(true);
  });
  it("explains itself only in privacy mode", () => {
    const relays = ["https://relay.example.org/"];
    expect(spaceRelayTrustRow(relays, "private").hint).toBe(true);
    expect(spaceRelayTrustRow(relays, "standard").hint).toBe(false);
    expect(spaceRelayTrustRow(relays, null).hint).toBe(false);
  });
});
