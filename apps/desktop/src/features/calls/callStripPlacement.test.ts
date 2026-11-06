import { describe, expect, it } from "vitest";
import { buildConversationRoute, buildSpaceChannelRoute } from "../../app/router/routeDescriptors";
import { callStripShown } from "./callStripPlacement";

const voice = {
  target: buildSpaceChannelRoute("space a", "voice"),
  scope: { kind: "scoped", spaceId: "space a", channelId: "voice", ready: true } as const,
  expanded: false,
};
const dm = {
  target: buildConversationRoute("peer"),
  scope: { kind: "dm", callId: "call", ready: true } as const,
  expanded: false,
};

describe("where the call strip shows", () => {
  it("shows on Home and in the call's own Space or group chat", () => {
    expect(callStripShown("/home", voice, false)).toBe(true);
    expect(callStripShown(voice.target, voice, false)).toBe(true);
    expect(callStripShown(buildSpaceChannelRoute("space a", "general"), voice, false)).toBe(true);
    expect(callStripShown("/messages/groups/space%20a", voice, false)).toBe(true);
  });

  it("stays off every other page, which reach the call through the voice bar", () => {
    for (const path of ["/people", "/spaces", "/workspaces", "/devices", "/spaces/space%20b",
      "/spaces/space%20ab"]) {
      expect(callStripShown(path, voice, false)).toBe(false);
    }
    expect(callStripShown(buildConversationRoute("other"), dm, false)).toBe(false);
  });

  it("shows anywhere while a route has folded the voice bar's column away", () => {
    expect(callStripShown("/workspaces", voice, true)).toBe(true);
  });

  it("steps aside while a canvas window shows the call's own room, unless expanded", () => {
    expect(callStripShown("/workspaces", voice, true, true)).toBe(false);
    expect(callStripShown("/home", voice, false, true)).toBe(false);
    expect(callStripShown("/workspaces", { ...voice, expanded: true }, true, true)).toBe(true);
  });

  it("keeps a DM call in its conversation and an expanded strip anywhere", () => {
    expect(callStripShown(dm.target, dm, false)).toBe(true);
    expect(callStripShown("/people", { ...dm, expanded: true }, false)).toBe(true);
  });
});
