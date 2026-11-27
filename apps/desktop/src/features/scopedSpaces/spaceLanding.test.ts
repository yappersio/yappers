import { expect, it } from "vitest";
import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { writeLastTextChannel } from "./lastTextChannel";
import { callChatChannel } from "./spaceLanding";

const channel = (channelId: string, channelType: "text" | "voice" | "forum", mode = "read_write") =>
  ({ channelId, channelType, mode }) as ScopedChannelSummary;

function memoryStorage() {
  const values = new Map<string, string>();
  return {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => void values.set(key, value),
  };
}

it("prefers the last text channel this device showed in the Space", () => {
  const storage = memoryStorage();
  const chatters = channel("chatters", "text"), current = channel("test-slow-mode-10", "text");
  writeLastTextChannel("space", current.channelId, storage);
  expect(callChatChannel("space", [channel("general-voice", "voice"), chatters, current], storage))
    .toBe(current);
  expect(callChatChannel("other-space", [channel("general-voice", "voice"), chatters, current], storage))
    .toBe(chatters);
});

it("the call chat is the voice channel's own chat when it has one", () => {
  const storage = memoryStorage();
  const chat = channel("chat", "text");
  writeLastTextChannel("space", "other", storage);
  const voice = { ...channel("lounge", "voice"), chatChannelId: chat.channelId };
  expect(callChatChannel("space", [voice, channel("other", "text"), chat], storage, voice.channelId))
    .toBe(chat);
});

it("ignores a remembered channel that is gone, then uses the first writable text channel, else the first", () => {
  const storage = memoryStorage();
  writeLastTextChannel("space", "gone", storage);
  const news = channel("news", "text", "read_only"), chat = channel("chat", "text");
  expect(callChatChannel("space", [channel("lounge", "voice"), news, chat], storage)).toBe(chat);
  expect(callChatChannel("space", [news, channel("lounge", "voice")], storage)).toBe(news);
  expect(callChatChannel("space", [channel("lounge", "voice")], storage)).toBeNull();
});

it("a Space with only forum channels has no call chat, so the call shows none", () => {
  expect(callChatChannel("space", [channel("general-voice", "voice"), channel("ideas", "forum")], memoryStorage())).toBeNull();
});
