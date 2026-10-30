import { expect, it } from "vitest";
import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { callChatChannel } from "./spaceLanding";

const channel = (channelId: string, channelType: "text" | "voice", mode = "read_write") =>
  ({ channelId, channelType, mode }) as ScopedChannelSummary;

it("chats in the first writable text channel, else the first text channel", () => {
  const news = channel("news", "text", "read_only"), chat = channel("chat", "text");
  expect(callChatChannel([channel("lounge", "voice"), news, chat])).toBe(chat);
  expect(callChatChannel([news, channel("lounge", "voice")])).toBe(news);
  expect(callChatChannel([channel("lounge", "voice")])).toBeNull();
});
