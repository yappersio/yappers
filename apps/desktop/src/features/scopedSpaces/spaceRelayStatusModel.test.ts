import { describe, expect, it } from "vitest";

import type { ScopedSpaceRelayStatus } from "../../bridge/scopedRelayBridge";
import { spaceRelayRows, spaceRelayTone } from "./spaceRelayStatusModel";

const ONE = "https://one.example.org/";
const TWO = "https://two.example.org/";
const THREE = "https://three.example.org/";

describe("spaceRelayRows", () => {
  it("keeps the Space's pinned order and marks only trusted relays", () => {
    const statuses: ScopedSpaceRelayStatus[] = [
      { url: THREE, trusted: false, connection: null, latencyMs: null },
      { url: ONE, trusted: true, connection: "connected", latencyMs: 42 },
      { url: TWO, trusted: true, connection: "connecting", latencyMs: null },
    ];
    expect(spaceRelayRows([ONE, TWO, THREE], statuses)).toEqual([
      { kind: "state", address: ONE, connection: "connected", latencyMs: 42 },
      { kind: "state", address: TWO, connection: "connecting", latencyMs: null },
      { kind: "address", address: THREE },
    ]);
  });

  it("shows an address alone while no status answers or a relay lost its status", () => {
    expect(spaceRelayRows([ONE, TWO], null)).toEqual([
      { kind: "address", address: ONE },
      { kind: "address", address: TWO },
    ]);
    expect(spaceRelayRows([ONE, TWO], [
      { url: ONE, trusted: true, connection: "connected", latencyMs: null },
    ])).toEqual([
      { kind: "state", address: ONE, connection: "connected", latencyMs: null },
      { kind: "address", address: TWO },
    ]);
  });

  it("drops a status for a relay the Space no longer pins", () => {
    expect(spaceRelayRows([TWO], [
      { url: ONE, trusted: true, connection: "connected", latencyMs: null },
    ])).toEqual([{ kind: "address", address: TWO }]);
  });

  it("does not invent a state for an untrusted relay that carries none", () => {
    expect(spaceRelayRows([ONE], [
      { url: ONE, trusted: false, connection: null, latencyMs: null },
    ])).toEqual([{ kind: "address", address: ONE }]);
  });
});

describe("spaceRelayTone", () => {
  it("tones the dot by what the relay does", () => {
    expect(spaceRelayTone("connected")).toBe("positive");
    expect(spaceRelayTone("connecting")).toBe("busy");
    expect(spaceRelayTone("unreachable")).toBe("warning");
  });
});
