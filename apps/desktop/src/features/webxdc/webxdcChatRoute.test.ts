import { describe, expect, it } from "vitest";

import { webxdcChatRoute } from "./webxdcChatRoute";

const ROOM = "a".repeat(64);
const CHANNEL = "b".repeat(64);
const PEER = "c".repeat(64);

describe("webxdcChatRoute", () => {
  it("leads a DM app to its conversation", () => {
    expect(webxdcChatRoute({ kind: "dm", peerAccountId: PEER, name: "Ada" }, [])).toBe(`/messages/classic/${PEER}`);
  });

  it("leads a group's app to the group page, not the Space channel", () => {
    const chat = { kind: "channel" as const, roomId: ROOM, channelId: CHANNEL, name: "Friends" };
    expect(webxdcChatRoute(chat, [{ groupId: ROOM }])).toBe(`/messages/groups/${ROOM}`);
  });

  it("leads a Space channel's or app room's app to the channel", () => {
    expect(webxdcChatRoute({ kind: "channel", roomId: ROOM, channelId: CHANNEL, name: "general" }, []))
      .toBe(`/spaces/${ROOM}/channels/${CHANNEL}`);
    expect(webxdcChatRoute({ kind: "room", roomId: ROOM, channelId: CHANNEL, name: "Chess" }, []))
      .toBe(`/spaces/${ROOM}/channels/${CHANNEL}`);
  });
});
