import { describe, expect, it } from "vitest";
import { spaceRelayTrustRow } from "./spaceRelayTrustModel";

const relays = ["https://relay.example.org/"];

describe("the Space relay trust row", () => {
  it("shows only for a Space whose relays are read and set", () => {
    expect(spaceRelayTrustRow(null, "trusted", "private")).toEqual({ visible: false, checked: false, note: null });
    expect(spaceRelayTrustRow([], "trusted", "private")).toEqual({ visible: false, checked: false, note: null });
    expect(spaceRelayTrustRow(relays, "off", "standard").visible).toBe(true);
  });
  it("is on only while every pinned relay is trusted", () => {
    expect(spaceRelayTrustRow(relays, "trusted", "private").checked).toBe(true);
    expect(spaceRelayTrustRow(relays, "off", "private").checked).toBe(false);
    expect(spaceRelayTrustRow(relays, "changed", "private").checked).toBe(false);
  });
  it("says a changed relay needs trust again, else explains the choice in every mode", () => {
    expect(spaceRelayTrustRow(relays, "changed", "standard").note).toBe("changed");
    expect(spaceRelayTrustRow(relays, "changed", "private").note).toBe("changed");
    expect(spaceRelayTrustRow(relays, "off", "private").note).toBe("hint");
    expect(spaceRelayTrustRow(relays, "off", "standard").note).toBe("hint");
    expect(spaceRelayTrustRow(relays, "trusted", "standard").note).toBe("hint");
    expect(spaceRelayTrustRow(relays, "off", null).note).toBe("hint");
  });
});
