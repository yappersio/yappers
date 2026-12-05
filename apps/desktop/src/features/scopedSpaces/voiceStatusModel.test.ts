import { describe, expect, it } from "vitest";

import { callConnectionLost, voiceStatusKind } from "./voiceStatusModel";

const base = { joining: false, offline: false, notice: null, mediaError: null } as const;

describe("voiceStatusKind", () => {
  it("is connected only while nothing is wrong", () => {
    expect(voiceStatusKind(base)).toBe("connected");
    expect(voiceStatusKind({ ...base, notice: "struggling" })).toBe("connected");
  });
  it("is reconnecting while offline or the call's links are down", () => {
    expect(voiceStatusKind({ ...base, offline: true })).toBe("reconnecting");
    expect(voiceStatusKind({ ...base, notice: "links_down" })).toBe("reconnecting");
    expect(voiceStatusKind({ ...base, notice: "reconnecting" })).toBe("reconnecting");
    expect(voiceStatusKind({ ...base, notice: "connection_lost" })).toBe("reconnecting");
  });
  it("keeps joining first and a lost connection above a media error", () => {
    expect(voiceStatusKind({ ...base, joining: true, offline: true })).toBe("joining");
    expect(voiceStatusKind({ ...base, mediaError: "x", offline: true })).toBe("reconnecting");
    expect(voiceStatusKind({ ...base, mediaError: "x" })).toBe("no_audio");
  });
  it("names the notices that mean a lost connection", () => {
    expect(callConnectionLost(null)).toBe(false);
    expect(callConnectionLost("full")).toBe(false);
    expect(callConnectionLost("links_down")).toBe(true);
  });
});
