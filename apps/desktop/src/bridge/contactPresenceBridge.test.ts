import { describe, expect, it } from "vitest";
import { parseContactPresence } from "./contactPresenceBridge";
const binding = { accountId: "a".repeat(64), localDeviceId: "b".repeat(64), localDeviceGeneration: 1 };
const value = () => ({ ...binding, capturedAtMs: 1000, partial: false,
  people: [{ accountId: "c".repeat(64), state: "online", hidden: false, lastSeenMs: null }] });
describe("privacy-aware native presence boundary", () => {
  it("accepts a fresh visible account with no physical-link field", () => {
    expect(parseContactPresence(value(), binding).people[0].state).toBe("online");
  });
  it("refuses wrong reader, duplicate peer and partial-online inventions", () => {
    expect(() => parseContactPresence({ ...value(), accountId: "d".repeat(64) }, binding)).toThrow();
    const duplicate = value(); duplicate.people.push(duplicate.people[0]);
    expect(() => parseContactPresence(duplicate, binding)).toThrow();
    expect(() => parseContactPresence({ ...value(), partial: true }, binding)).toThrow();
  });
  it("hidden or unknown cannot borrow last-seen or online claims", () => {
    for (const row of [{ state: "online", hidden: true, lastSeenMs: null }, { state: "offline", hidden: true, lastSeenMs: 999 },
      { state: "unknown", hidden: false, lastSeenMs: 999 }]) {
      expect(() => parseContactPresence({ ...value(), people: [{ accountId: "c".repeat(64), ...row }] }, binding)).toThrow();
    }
  });
});
