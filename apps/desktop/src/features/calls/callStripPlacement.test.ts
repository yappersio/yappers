import { describe, expect, it } from "vitest";
import { buildConversationRoute, buildSpaceChannelRoute } from "../../app/router/routeDescriptors";
import { callStripShown } from "./callStripPlacement";

const voice = {
  target: buildSpaceChannelRoute("space a", "voice"),
  scope: { kind: "scoped", spaceId: "space a", channelId: "voice", ready: true } as const,
};
const dm = {
  target: buildConversationRoute("peer"),
  scope: { kind: "dm", callId: "call", ready: true } as const,
};

describe("where the call strip shows", () => {
  it("shows on Home, the way back to the call", () => {
    expect(callStripShown("/home", voice, false)).toBe(true);
    expect(callStripShown("/home", dm, false)).toBe(true);
  });

  it("never shows in the call's own place, which has the call's own row", () => {
    expect(callStripShown(voice.target, voice, false)).toBe(false);
    expect(callStripShown(buildSpaceChannelRoute("space a", "general"), voice, false)).toBe(false);
    expect(callStripShown("/messages/groups/space%20a", voice, false)).toBe(false);
    expect(callStripShown(dm.target, dm, false)).toBe(false);
    expect(callStripShown(dm.target, dm, true)).toBe(false);
  });

  it("stays off every other page, which reach the call through the voice bar", () => {
    for (const path of ["/people", "/spaces", "/workspaces", "/devices", "/spaces/space%20b",
      "/spaces/space%20ab"]) {
      expect(callStripShown(path, voice, false)).toBe(false);
    }
    expect(callStripShown(buildConversationRoute("other"), dm, false)).toBe(false);
  });

  it("shows anywhere but the call's place while a route has folded the voice bar's column away",
    () => {
      expect(callStripShown("/workspaces", voice, true)).toBe(true);
      expect(callStripShown(buildConversationRoute("other"), dm, true)).toBe(true);
    });

  it("steps aside while a canvas window shows the call's own room", () => {
    expect(callStripShown("/workspaces", voice, true, true)).toBe(false);
    expect(callStripShown("/home", voice, false, true)).toBe(false);
  });
});
