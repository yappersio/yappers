import { describe, expect, it, vi } from "vitest";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
import { invoke } from "@tauri-apps/api/core";
import { parseScopedSpaceRelays, scopedSetSpaceRelayTrust } from "./scopedRelayBridge";

const SPACE = "a".repeat(64);
const answer = { relays: ["https://relay.example.org/"], trusted: false };

describe("the Space relays boundary", () => {
  it("takes the relays with the device's trust and nothing else", () => {
    expect(parseScopedSpaceRelays(answer)).toEqual(answer);
    for (const value of [
      null, { relays: [] }, { ...answer, extra: 1 }, { ...answer, trusted: "yes" },
      { ...answer, relays: ["a", "b", "c", "d"] }, { ...answer, relays: [""] },
    ]) {
      expect(() => parseScopedSpaceRelays(value)).toThrow();
    }
  });
  it("saves the trust through its own command and checks the answer", async () => {
    vi.mocked(invoke).mockResolvedValue({ ...answer, trusted: true });
    expect(await scopedSetSpaceRelayTrust(SPACE, true)).toEqual({ ...answer, trusted: true });
    expect(invoke).toHaveBeenLastCalledWith("scoped_set_space_relay_trust", { spaceId: SPACE, trusted: true });
    await expect(scopedSetSpaceRelayTrust(SPACE, false)).rejects.toThrow();
  });
});
