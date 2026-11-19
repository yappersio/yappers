import { describe, expect, it } from "vitest";

import { liveBadgeMode, screenBadgeKey } from "./liveBadgeModel";
import type { MediaEntryState } from "./watchController";

const AIKO = { accountId: "account-aiko", deviceId: "device-aiko" };
const AIKO_LAPTOP = { accountId: "account-aiko", deviceId: "device-laptop" };
const KENJI = { accountId: "account-kenji", deviceId: "device-kenji" };
const FREE = { own: false, blocked: false };

function entry(peer: typeof AIKO | null, phase: MediaEntryState["phase"]): MediaEntryState {
  return {
    key: peer === null ? "" : screenBadgeKey(peer),
    peer,
    track: "screen",
    phase,
    session: peer === null ? 0 : 1,
    canvasVersion: 0,
    info: null,
    playing: phase === "watching",
    size: null,
    notice: null,
    catchingUp: false,
    video: true,
    serving: null,
    ended: null,
    stats: null,
  };
}

describe("what a LIVE badge does", () => {
  it("watches on one click where nothing is watched", () => {
    expect(liveBadgeMode(entry(null, "idle"), AIKO, FREE)).toBe("watch");
  });

  it("only says live for this device's own share and for someone the reader blocked", () => {
    expect(liveBadgeMode(entry(null, "idle"), AIKO, { own: true, blocked: false })).toBe("static");
    expect(liveBadgeMode(entry(null, "idle"), AIKO, { own: false, blocked: true })).toBe("static");
    expect(liveBadgeMode(entry(AIKO, "watching"), AIKO, { own: true, blocked: false }))
      .toBe("static");
  });

  it("shows the sharer being reached, and the sharer watched", () => {
    expect(liveBadgeMode(entry(AIKO, "starting"), AIKO, FREE)).toBe("pending");
    expect(liveBadgeMode(entry(AIKO, "watching"), AIKO, FREE)).toBe("watching");
  });

  it("leaves every other sharer watchable: one screen is watched at a time, and may switch", () => {
    expect(liveBadgeMode(entry(KENJI, "watching"), AIKO, FREE)).toBe("watch");
    expect(liveBadgeMode(entry(KENJI, "starting"), AIKO, FREE)).toBe("watch");
  });

  it("tells one device of a person from another", () => {
    expect(liveBadgeMode(entry(AIKO, "watching"), AIKO_LAPTOP, FREE)).toBe("watch");
  });

  it("takes a watch that just ended for one to start again", () => {
    expect(liveBadgeMode(entry(AIKO, "idle"), AIKO, FREE)).toBe("watch");
  });
});
