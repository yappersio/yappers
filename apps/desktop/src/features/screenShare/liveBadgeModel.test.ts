import { describe, expect, it } from "vitest";

import { liveBadgeMode } from "./liveBadgeModel";

const AIKO = { accountId: "account-aiko", deviceId: "device-aiko" };
const AIKO_LAPTOP = { accountId: "account-aiko", deviceId: "device-laptop" };
const KENJI = { accountId: "account-kenji", deviceId: "device-kenji" };
const FREE = { own: false, blocked: false };

describe("what a LIVE badge does", () => {
  it("watches on one click where nothing is watched", () => {
    expect(liveBadgeMode({ phase: "idle", sharer: null }, AIKO, FREE)).toBe("watch");
  });

  it("only says live for this device's own share and for someone the reader blocked", () => {
    const idle = { phase: "idle", sharer: null } as const;
    expect(liveBadgeMode(idle, AIKO, { own: true, blocked: false })).toBe("static");
    expect(liveBadgeMode(idle, AIKO, { own: false, blocked: true })).toBe("static");
    const watching = { phase: "watching", sharer: AIKO } as const;
    expect(liveBadgeMode(watching, AIKO, { own: true, blocked: false })).toBe("static");
  });

  it("shows the sharer being reached, and the sharer watched", () => {
    expect(liveBadgeMode({ phase: "starting", sharer: AIKO }, AIKO, FREE)).toBe("pending");
    expect(liveBadgeMode({ phase: "watching", sharer: AIKO }, AIKO, FREE)).toBe("watching");
  });

  it("leaves every other sharer watchable: a viewer watches one stream at a time, and may switch", () => {
    expect(liveBadgeMode({ phase: "watching", sharer: KENJI }, AIKO, FREE)).toBe("watch");
    expect(liveBadgeMode({ phase: "starting", sharer: KENJI }, AIKO, FREE)).toBe("watch");
  });

  it("tells one device of a person from another", () => {
    expect(liveBadgeMode({ phase: "watching", sharer: AIKO }, AIKO_LAPTOP, FREE)).toBe("watch");
  });

  it("takes a watch that just ended for one to start again", () => {
    expect(liveBadgeMode({ phase: "idle", sharer: AIKO }, AIKO, FREE)).toBe("watch");
  });
});
