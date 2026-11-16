import { describe, expect, it, vi } from "vitest";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
import { invoke } from "@tauri-apps/api/core";
import {
  parseScopedSpaceRelayStatus, parseScopedSpaceRelays, scopedSetSpaceRelayTrust, scopedSpaceRelayStatus,
} from "./scopedRelayBridge";

const SPACE = "a".repeat(64);
const answer = { relays: ["https://relay.example.org/"], trust: "off" };

describe("the Space relays boundary", () => {
  it("takes the relays with the device's trust and nothing else", () => {
    expect(parseScopedSpaceRelays(answer)).toEqual(answer);
    expect(parseScopedSpaceRelays({ ...answer, trust: "changed" }).trust).toBe("changed");
    for (const value of [
      null, { relays: [] }, { ...answer, extra: 1 }, { ...answer, trust: true }, { ...answer, trust: "maybe" },
      { ...answer, relays: ["a", "b", "c", "d"] }, { ...answer, relays: [""] },
    ]) {
      expect(() => parseScopedSpaceRelays(value)).toThrow();
    }
  });
  it("saves the trust of the relays seen through its own command and checks the answer", async () => {
    vi.mocked(invoke).mockResolvedValue({ ...answer, trust: "trusted" });
    expect(await scopedSetSpaceRelayTrust(SPACE, answer.relays, true)).toEqual({ ...answer, trust: "trusted" });
    expect(invoke).toHaveBeenLastCalledWith("scoped_set_space_relay_trust", { spaceId: SPACE, relays: answer.relays, trusted: true });
    await expect(scopedSetSpaceRelayTrust(SPACE, answer.relays, false)).rejects.toThrow();
    vi.mocked(invoke).mockResolvedValue({ ...answer, trust: "changed" });
    await expect(scopedSetSpaceRelayTrust(SPACE, answer.relays, true)).rejects.toThrow();
  });
});

describe("the Space relay status boundary", () => {
  const live = {
    relays: [
      { url: "https://relay.example.org/", trusted: true, connection: "connected", latencyMs: 42 },
      { url: "https://next.example.org/", trusted: true, connection: "connecting" },
      { url: "https://other.example.org/", trusted: false },
    ],
  };

  it("reads a trusted relay's state and leaves an untrusted one address only", () => {
    expect(parseScopedSpaceRelayStatus(live)).toEqual([
      { url: "https://relay.example.org/", trusted: true, connection: "connected", latencyMs: 42 },
      { url: "https://next.example.org/", trusted: true, connection: "connecting", latencyMs: null },
      { url: "https://other.example.org/", trusted: false, connection: null, latencyMs: null },
    ]);
    expect(parseScopedSpaceRelayStatus({ relays: [] })).toEqual([]);
    for (const value of [
      null, {}, { relays: live.relays, extra: 1 },
      { relays: [{ ...live.relays[0], connection: "unknown" }] },
      { relays: [{ ...live.relays[1], latencyMs: null }] },
      { relays: [live.relays[2], { ...live.relays[2], connection: "connected" }] },
      { relays: [{ ...live.relays[0], trusted: false }] },
      { relays: [live.relays[0], live.relays[1], live.relays[2], live.relays[0]] },
    ]) {
      expect(() => parseScopedSpaceRelayStatus(value)).toThrow();
    }
  });

  it("asks its own command for the Space's live rows", async () => {
    vi.mocked(invoke).mockResolvedValue(live);
    await scopedSpaceRelayStatus(SPACE);
    expect(invoke).toHaveBeenLastCalledWith("scoped_space_relay_status", { spaceId: SPACE });
  });
});
