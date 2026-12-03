import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  getPresenceSettings,
  listenForScopedTyping,
  SCOPED_TYPING_CHANGED_EVENT,
  scopedChannelTypers,
  scopedSetTyping,
  scopedSpacePresence,
  setPresenceSettings,
} from "./scopedPresenceBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
}));

const SPACE = "a".repeat(64);
const CHANNEL = "b".repeat(64);
const ALICE = "c".repeat(64);
const BOB = "d".repeat(64);

function member(overrides: Record<string, unknown> = {}) {
  return {
    accountId: ALICE,
    online: true,
    lastSeenMs: 1_700_000_000_000,
    link: { path: "direct", rttMs: 24 },
    ...overrides,
  };
}

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(listen).mockReset();
});

describe("scopedSpacePresence", () => {
  it("reads online, offline and hidden members with their links", async () => {
    const response = {
      members: [
        member(),
        member({ accountId: BOB, link: { path: "relayed", rttMs: null } }),
        member({ online: false, lastSeenMs: 5, link: null }),
        member({ online: false, lastSeenMs: null, link: null }),
        member({ link: { path: "unknown", rttMs: 0 } }),
        member({ link: null }),
      ],
      sharing: false,
    };
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedSpacePresence(SPACE)).resolves.toEqual(response);
    expect(invoke).toHaveBeenCalledWith("scoped_space_presence", { spaceId: SPACE });
  });

  it.each([
    ["an unknown path", { members: [member({ link: { path: "p2p", rttMs: 1 } })], sharing: true }],
    ["a link for an offline member", { members: [member({ online: false })], sharing: true }],
    ["a negative rtt", { members: [member({ link: { path: "direct", rttMs: -1 } })], sharing: true }],
    ["an rtt past u32", { members: [member({ link: { path: "direct", rttMs: 2 ** 32 } })], sharing: true }],
    ["a link with an extra key", { members: [member({ link: { path: "direct", rttMs: 1, via: 1 } })], sharing: true }],
    ["a fractional last seen", { members: [member({ lastSeenMs: 1.5 })], sharing: true }],
    ["a malformed account id", { members: [member({ accountId: "ALICE" })], sharing: true }],
    ["a member with an extra key", { members: [member({ name: "Alice" })], sharing: true }],
    ["a missing sharing flag", { members: [] }],
    ["an extra key", { members: [], sharing: true, extra: 1 }],
  ])("rejects %s", async (_, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedSpacePresence(SPACE)).rejects.toThrow();
  });

  it("carries a bounded activity only while the member is online", async () => {
    const activity = { kind: "playing", name: "Counter-Strike 2", startedAtMs: 1_700_000_000_000 };
    vi.mocked(invoke).mockResolvedValue({
      members: [member({ activity })],
      sharing: true,
    });
    await expect(scopedSpacePresence(SPACE)).resolves.toMatchObject({
      members: [{ activity }],
    });
    vi.mocked(invoke).mockResolvedValue({
      members: [member({ online: false, lastSeenMs: 5, link: null, activity })],
      sharing: true,
    });
    await expect(scopedSpacePresence(SPACE)).rejects.toThrow();
    vi.mocked(invoke).mockResolvedValue({
      members: [member({ activity: { ...activity, kind: "watching" } })],
      sharing: true,
    });
    await expect(scopedSpacePresence(SPACE)).rejects.toThrow();
  });

  it("refuses a malformed space id before invoking", async () => {
    await expect(scopedSpacePresence("space")).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("asks for a voice channel's people alone, validated as the whole list is", async () => {
    const response = { members: [member()], sharing: true };
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedSpacePresence(SPACE, CHANNEL)).resolves.toEqual(response);
    expect(invoke).toHaveBeenCalledWith("scoped_space_presence", {
      spaceId: SPACE,
      channelId: CHANNEL,
    });
    vi.mocked(invoke).mockResolvedValue({ members: [member({ online: false })], sharing: true });
    await expect(scopedSpacePresence(SPACE, CHANNEL)).rejects.toMatchObject({
      code: "bridge_validation_failed",
    });
  });

  it("refuses a malformed channel id before invoking", async () => {
    await expect(scopedSpacePresence(SPACE, "channel")).rejects.toMatchObject({
      code: "bridge_validation_failed",
    });
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("scopedSetTyping", () => {
  it("sends the typing flag", async () => {
    vi.mocked(invoke).mockResolvedValue(null);
    await expect(scopedSetTyping(SPACE, CHANNEL, true)).resolves.toBeUndefined();
    expect(invoke).toHaveBeenCalledWith("scoped_set_typing", {
      spaceId: SPACE,
      channelId: CHANNEL,
      typing: true,
    });
  });

  it("refuses malformed input before invoking", async () => {
    await expect(scopedSetTyping(SPACE, "channel", false)).rejects.toThrow();
    await expect(scopedSetTyping(SPACE, CHANNEL, "yes" as unknown as boolean)).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("scopedChannelTypers", () => {
  it("reads the channel's typers", async () => {
    const typers = { spaceId: SPACE, channelId: CHANNEL, accountIds: [BOB, ALICE] };
    vi.mocked(invoke).mockResolvedValue(typers);
    await expect(scopedChannelTypers(SPACE, CHANNEL)).resolves.toEqual(typers);
    expect(invoke).toHaveBeenCalledWith("scoped_channel_typers", {
      spaceId: SPACE,
      channelId: CHANNEL,
    });
  });

  it.each([
    ["a missing key", { spaceId: SPACE, channelId: CHANNEL }],
    ["an extra key", { spaceId: SPACE, channelId: CHANNEL, accountIds: [], extra: 1 }],
    ["a malformed account id", { spaceId: SPACE, channelId: CHANNEL, accountIds: ["bob"] }],
    ["too many typers", { spaceId: SPACE, channelId: CHANNEL, accountIds: Array(33).fill(BOB) }],
    ["another channel", { spaceId: SPACE, channelId: ALICE, accountIds: [] }],
    ["another space", { spaceId: ALICE, channelId: CHANNEL, accountIds: [] }],
  ])("rejects %s", async (_, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedChannelTypers(SPACE, CHANNEL)).rejects.toThrow();
  });

  it("refuses malformed ids before invoking", async () => {
    await expect(scopedChannelTypers("space", CHANNEL)).rejects.toThrow();
    await expect(scopedChannelTypers(SPACE, "channel")).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("presence settings", () => {
  it("reads and writes both settings", async () => {
    vi.mocked(invoke).mockResolvedValue({ shareStatus: true, typingIndicators: true });
    await expect(getPresenceSettings()).resolves.toEqual({
      shareStatus: true,
      typingIndicators: true,
    });
    expect(invoke).toHaveBeenCalledWith("get_presence_settings");

    vi.mocked(invoke).mockResolvedValue({ shareStatus: false, typingIndicators: true });
    await expect(
      setPresenceSettings({ shareStatus: false, typingIndicators: true }),
    ).resolves.toEqual({ shareStatus: false, typingIndicators: true });
    expect(invoke).toHaveBeenLastCalledWith("set_presence_settings", {
      shareStatus: false,
      typingIndicators: true,
    });
  });

  it.each([
    ["a missing setting", { shareStatus: true }],
    ["a non-boolean setting", { shareStatus: "on", typingIndicators: true }],
    ["an extra key", { shareStatus: true, typingIndicators: true, lastSeen: true }],
  ])("rejects %s", async (_, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(getPresenceSettings()).rejects.toThrow();
  });
});

describe("listenForScopedTyping", () => {
  function captureHandler(): (event: { payload: unknown }) => void {
    const [name, handler] = vi.mocked(listen).mock.calls[0] as unknown as [
      string,
      (event: { payload: unknown }) => void,
    ];
    expect(name).toBe(SCOPED_TYPING_CHANGED_EVENT);
    return handler;
  }

  it("hands on well-formed events and drops malformed ones", async () => {
    vi.mocked(listen).mockResolvedValue(() => {});
    const received: unknown[] = [];
    await listenForScopedTyping((event) => received.push(event));
    const handler = captureHandler();

    const typing = { spaceId: SPACE, channelId: CHANNEL, accountIds: [BOB, ALICE] };
    handler({ payload: typing });
    handler({ payload: { spaceId: SPACE, channelId: CHANNEL, accountIds: [] } });
    handler({ payload: { spaceId: SPACE, channelId: CHANNEL, accountIds: ["bob"] } });
    handler({ payload: { spaceId: SPACE, channelId: CHANNEL } });
    handler({ payload: { ...typing, extra: 1 } });
    handler({
      payload: { spaceId: SPACE, channelId: CHANNEL, accountIds: Array(33).fill(ALICE) },
    });

    expect(received).toEqual([typing, { spaceId: SPACE, channelId: CHANNEL, accountIds: [] }]);
  });
});
