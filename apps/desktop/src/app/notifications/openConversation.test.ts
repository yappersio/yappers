import { describe, expect, it } from "vitest";

import { buildMessagesClassicRoute, buildSpaceChannelRoute, buildSpaceRoute } from "../router/routeDescriptors";
import { ALICE, GENERAL, SPACE } from "./notificationFixtures";
import { isChannelOpen, isDirectOpen, openConversationOf } from "./openConversation";

describe("openConversationOf", () => {
  it("reads a Space channel from its route", () => {
    expect(openConversationOf(buildSpaceChannelRoute(SPACE, GENERAL))).toEqual({
      kind: "channel",
      spaceId: SPACE,
      channelId: GENERAL,
    });
    expect(openConversationOf(`${buildSpaceChannelRoute(SPACE, GENERAL)}/`)).toEqual({
      kind: "channel",
      spaceId: SPACE,
      channelId: GENERAL,
    });
  });

  it("reads a direct conversation from its route", () => {
    expect(openConversationOf(buildMessagesClassicRoute(ALICE))).toEqual({
      kind: "direct",
      peerAccountId: ALICE,
    });
  });

  it("decodes what the route encodes", () => {
    expect(openConversationOf("/spaces/a%20b/channels/c%2Fd")).toEqual({
      kind: "channel",
      spaceId: "a b",
      channelId: "c/d",
    });
  });

  it("names nothing on any other route", () => {
    expect(openConversationOf("/home")).toBeNull();
    expect(openConversationOf("/spaces")).toBeNull();
    expect(openConversationOf(buildSpaceRoute(SPACE))).toBeNull();
    expect(openConversationOf(buildMessagesClassicRoute(null))).toBeNull();
    expect(openConversationOf("/messages")).toBeNull();
    expect(openConversationOf("/messages/canvases/canvas-1")).toBeNull();
    expect(openConversationOf("/settings/notifications")).toBeNull();
    expect(openConversationOf("")).toBeNull();
  });

  it("names nothing for a route that does not decode", () => {
    expect(openConversationOf("/spaces/%E0%A4%A/channels/x")).toBeNull();
    expect(openConversationOf("/messages/classic/%")).toBeNull();
  });

  it("names nothing for a route with more segments than a conversation has", () => {
    expect(openConversationOf(`${buildSpaceChannelRoute(SPACE, GENERAL)}/extra`)).toBeNull();
    expect(openConversationOf(`${buildMessagesClassicRoute(ALICE)}/extra`)).toBeNull();
  });
});

describe("the open conversation checks", () => {
  const channel = openConversationOf(buildSpaceChannelRoute(SPACE, GENERAL));
  const direct = openConversationOf(buildMessagesClassicRoute(ALICE));

  it("matches a channel by both ids", () => {
    expect(isChannelOpen(channel, SPACE, GENERAL)).toBe(true);
    expect(isChannelOpen(channel, SPACE, "other")).toBe(false);
    expect(isChannelOpen(channel, "other", GENERAL)).toBe(false);
    expect(isChannelOpen(direct, SPACE, GENERAL)).toBe(false);
    expect(isChannelOpen(null, SPACE, GENERAL)).toBe(false);
  });

  it("matches a direct conversation by the friend", () => {
    expect(isDirectOpen(direct, ALICE)).toBe(true);
    expect(isDirectOpen(direct, "other")).toBe(false);
    expect(isDirectOpen(channel, ALICE)).toBe(false);
    expect(isDirectOpen(null, ALICE)).toBe(false);
  });
});
