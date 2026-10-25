import { afterEach, describe, expect, it } from "vitest";

import { buildMessagesClassicRoute, buildWorkspaceRoute } from "../router/routeDescriptors";
import { ALICE, GENERAL, SPACE } from "./notificationFixtures";
import { isChannelOpen, isDirectOpen, openConversationOf } from "./openConversation";
import {
  publishWorkspaceConversation,
  workspaceConversation,
  workspaceOpenConversation,
} from "./workspaceConversation";

describe("the focused Workspace window as the open conversation", () => {
  let withdraw: () => void = () => {};
  afterEach(() => withdraw());

  it("names a direct chat, a group and a channel, and nothing for calls, pins or files", () => {
    expect(workspaceOpenConversation({ kind: "dm", peerId: ALICE })).toEqual({ kind: "direct", peerAccountId: ALICE });
    expect(workspaceOpenConversation({ kind: "group", groupId: "group-1", channelId: "text-1" })).toEqual({
      kind: "channel",
      spaceId: "group-1",
      channelId: "text-1",
    });
    expect(workspaceOpenConversation({ kind: "channel", spaceId: SPACE, channelId: GENERAL })).toEqual({
      kind: "channel",
      spaceId: SPACE,
      channelId: GENERAL,
    });
    const chat = { kind: "channel", spaceId: SPACE, channelId: GENERAL } as const;
    expect(workspaceOpenConversation({ kind: "voice", spaceId: SPACE, channelId: "lounge" })).toBeNull();
    expect(workspaceOpenConversation({ kind: "pins", source: chat })).toBeNull();
    expect(workspaceOpenConversation({ kind: "files", source: chat })).toBeNull();
    expect(workspaceOpenConversation(null)).toBeNull();
  });

  it("is the open conversation on the Workspace routes only", () => {
    withdraw = publishWorkspaceConversation({ kind: "direct", peerAccountId: ALICE });
    expect(isDirectOpen(openConversationOf(buildWorkspaceRoute()), ALICE)).toBe(true);
    expect(isDirectOpen(openConversationOf(buildWorkspaceRoute("ws-2")), ALICE)).toBe(true);
    expect(openConversationOf("/home")).toBeNull();
    expect(openConversationOf(buildMessagesClassicRoute("someone-else"))).toEqual({
      kind: "direct",
      peerAccountId: "someone-else",
    });
  });

  it("follows focus, and a stale cleanup never withdraws the newer window", () => {
    const first = publishWorkspaceConversation({ kind: "direct", peerAccountId: ALICE });
    withdraw = publishWorkspaceConversation({ kind: "channel", spaceId: SPACE, channelId: GENERAL });
    first();
    expect(isChannelOpen(openConversationOf(buildWorkspaceRoute()), SPACE, GENERAL)).toBe(true);
    withdraw();
    expect(workspaceConversation()).toBeNull();
    expect(openConversationOf(buildWorkspaceRoute())).toBeNull();
  });
});
