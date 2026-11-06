import { describe, expect, it } from "vitest";
import { parseMailboxRouteText } from "./mailboxSettingsModel";
const SOURCE = {storeId:Array(16).fill(1),serviceKey:Array(32).fill(2),catalogEntry:[0,255]};
describe("mailbox route text", () => {
  it("reads exact source bytes", () => {
    expect(parseMailboxRouteText(JSON.stringify([SOURCE]))).toEqual({ok:true,sources:[SOURCE]});
  });
  it("refuses malformed or endpoint-only configuration", () => {
    for (const text of ["", "{", JSON.stringify({endpoint_id:"a".repeat(64)}), JSON.stringify(Array(65).fill(SOURCE)), "x".repeat(1024*1024+1)]) {
      expect(parseMailboxRouteText(text).ok).toBe(false);
    }
    expect(parseMailboxRouteText(JSON.stringify([{...SOURCE,catalogEntry:Array(2363).fill(0)}])).ok).toBe(false);
  });
});
