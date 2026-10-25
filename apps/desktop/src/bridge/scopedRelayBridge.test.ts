import { describe, expect, it, vi } from "vitest";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
import { invoke } from "@tauri-apps/api/core";
import { parseScopedSpaceRelays, scopedSetSpaceRelayTrust } from "./scopedRelayBridge";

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
