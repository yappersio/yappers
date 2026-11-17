import { beforeEach, describe, expect, it, vi } from "vitest";

import { scopedSpaceChannels, scopedUpdateChannel } from "../../bridge/scopedSpacesBridge";

import { channelIconSaveNeeded, setScopedChannelIconAction } from "./scopedChannelIconActions";
import { scopedChannelsKey } from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

vi.mock("../../bridge/scopedSpacesBridge", () => ({
  scopedSpaceChannels: vi.fn(),
  scopedUpdateChannel: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);
const OPERATION_ID = "c".repeat(64);

function listWith(icon: string | null) {
  return {
    channels: [
      {
        channelId: CHANNEL_ID,
        name: "general",
        mode: "read_write" as const,
        channelType: "text" as const,
        isPrivate: false,
        unreadCount: 0,
        categoryId: null,
        topic: null,
        icon,
        pinnedCount: 0,
        removedMemberMayRead: false,
      },
    ],
    categories: [],
  };
}

beforeEach(() => {
  vi.mocked(scopedUpdateChannel).mockReset();
  vi.mocked(scopedSpaceChannels).mockReset();
  vi.mocked(scopedUpdateChannel).mockResolvedValue({ operationId: OPERATION_ID });
});

describe("setScopedChannelIconAction", () => {
  it("sets the icon alone, then shows it from the refetched channel list", async () => {
    vi.mocked(scopedSpaceChannels).mockResolvedValue(listWith("crown"));
    const store = createScopedSpaceQueryStore();

    const result = await setScopedChannelIconAction(store, SPACE_ID, CHANNEL_ID, "crown");

    expect(result).toEqual({ ok: true });
    expect(scopedUpdateChannel).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID, { icon: "crown" });
    const entry = store.getState().entries[scopedChannelsKey(SPACE_ID)];
    expect(entry?.kind === "channels" ? entry.channels[0]?.icon : undefined).toBe("crown");
  });

  it("clears the icon with null, never with a name or a topic beside it", async () => {
    vi.mocked(scopedSpaceChannels).mockResolvedValue(listWith(null));

    await setScopedChannelIconAction(createScopedSpaceQueryStore(), SPACE_ID, CHANNEL_ID, null);

    expect(scopedUpdateChannel).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID, { icon: null });
  });

  it("surfaces the bridge's typed refusal and refetches nothing", async () => {
    vi.mocked(scopedUpdateChannel).mockRejectedValue({ code: "scoped_rejected" });
    const store = createScopedSpaceQueryStore();

    const result = await setScopedChannelIconAction(store, SPACE_ID, CHANNEL_ID, "crown");

    expect(result).toEqual({ ok: false, errorCode: "scoped_rejected" });
    expect(scopedSpaceChannels).not.toHaveBeenCalled();
    expect(store.getState().entries).toEqual({});
  });

  it("says so when the channel was deleted meanwhile", async () => {
    vi.mocked(scopedUpdateChannel).mockRejectedValue({ code: "scoped_not_found" });

    await expect(
      setScopedChannelIconAction(createScopedSpaceQueryStore(), SPACE_ID, CHANNEL_ID, "crown"),
    ).resolves.toEqual({ ok: false, errorCode: "scoped_not_found" });
  });
});

describe("channelIconSaveNeeded", () => {
  it("starts a save for a different icon while none runs", () => {
    expect(channelIconSaveNeeded(null, "crown", null)).toBe(true);
    expect(channelIconSaveNeeded(null, "crown", "flame")).toBe(true);
    expect(channelIconSaveNeeded(null, null, "flame")).toBe(true);
  });

  it("starts none for the icon the channel already has: choosing it again is no change", () => {
    expect(channelIconSaveNeeded(null, "flame", "flame")).toBe(false);
    expect(channelIconSaveNeeded(null, null, null)).toBe(false);
  });

  it("starts none while another save runs, so a double click cannot race itself", () => {
    expect(channelIconSaveNeeded({ icon: "crown" }, "crown", null)).toBe(false);
    expect(channelIconSaveNeeded({ icon: "crown" }, "flame", null)).toBe(false);
    expect(channelIconSaveNeeded({ icon: null }, "flame", "crown")).toBe(false);
  });
});
