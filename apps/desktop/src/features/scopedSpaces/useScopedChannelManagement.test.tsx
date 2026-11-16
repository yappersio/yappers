import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";

import {
  isListedScopedChannel,
  scopedChannelDeleteRequest,
} from "./useScopedChannelManagement";
import { scopedChannelsKey } from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore, type ScopedQueryStatus } from "./scopedSpaceQueryStore";

const SPACE_ID = "a".repeat(64);
const GENERAL = "b".repeat(64);
const LOUNGE = "c".repeat(64);
const copy = enCatalog.spaceManage;

function channel(channelId: string, name: string, channelType: "text" | "voice" = "text"): ScopedChannelSummary {
  return {
    channelId,
    name,
    mode: "read_write",
    channelType,
    isPrivate: false,
    unreadCount: 0,
    categoryId: null,
    topic: null,
    icon: null,
    pinnedCount: 0,
    removedMemberMayRead: false,
  };
}

function storeWith(channels: ScopedChannelSummary[], status: ScopedQueryStatus = "ready") {
  const store = createScopedSpaceQueryStore();
  store.getState().replace(scopedChannelsKey(SPACE_ID), {
    kind: "channels",
    spaceId: SPACE_ID,
    status,
    requestGeneration: 1,
    errorCode: null,
    channels,
    categories: [],
  });
  return store;
}

describe("isListedScopedChannel", () => {
  it("holds while nothing has settled, since the list says nothing yet", () => {
    expect(isListedScopedChannel(createScopedSpaceQueryStore(), SPACE_ID, GENERAL)).toBe(true);
    expect(isListedScopedChannel(storeWith([], "refreshing"), SPACE_ID, GENERAL)).toBe(true);
  });

  it("follows a settled list: listed while it shows the channel, not once it does not", () => {
    const store = storeWith([channel(GENERAL, "general")]);
    expect(isListedScopedChannel(store, SPACE_ID, GENERAL)).toBe(true);
    expect(isListedScopedChannel(store, SPACE_ID, LOUNGE)).toBe(false);
  });
});

describe("scopedChannelDeleteRequest", () => {
  function request(overrides: Partial<Parameters<typeof scopedChannelDeleteRequest>[0]> = {}) {
    return scopedChannelDeleteRequest({
      spaceId: SPACE_ID,
      channel: channel(GENERAL, "general"),
      copy,
      connected: false,
      sharing: false,
      isCurrent: () => true,
      run: async () => ({ ok: true }),
      ...overrides,
    });
  }

  it("names the channel, says what goes and that it cannot be undone, in danger tone", () => {
    const built = request();
    expect(built.title).toBe("Delete #general?");
    expect(built.description).toContain("can't be undone");
    expect(built.description).toContain("messages");
    expect(built.confirmLabel).toBe("Delete channel");
    expect(built.tone).toBe("danger");
    // A plain confirmation: no name to type, and no extra detail.
    expect(built.typeToConfirm).toBeUndefined();
    expect(built.details).toBeUndefined();
  });

  it("says the call ends with a voice channel, and warns a device that is in it", () => {
    const voice = request({ channel: channel(LOUNGE, "Lounge", "voice") });
    expect(voice.description).toContain("call");
    expect(voice.description).not.toContain("messages");
    const inCall = request({ channel: channel(LOUNGE, "Lounge", "voice"), connected: true });
    expect(renderToStaticMarkup(<>{inCall.details}</>)).toContain("deleting it disconnects you");
  });

  it("says the stream stops too for a device that shares its screen in the call", () => {
    const sharing = request({
      channel: channel(LOUNGE, "Lounge", "voice"),
      connected: true,
      sharing: true,
    });
    const shown = renderToStaticMarkup(<>{sharing.details}</>);
    expect(shown).toContain("stops your stream");
    expect(shown).toContain("stops your stream");
    // A device that only listens is told about the call alone; one that is not in it, nothing.
    const listening = request({ channel: channel(LOUNGE, "Lounge", "voice"), connected: true });
    expect(renderToStaticMarkup(<>{listening.details}</>)).not.toContain("stream");
    expect(request({ channel: channel(LOUNGE, "Lounge", "voice"), sharing: true }).details).toBeUndefined();
  });

  it("closes itself, with a word for why, once the channel is deleted meanwhile", () => {
    let listed = true;
    const built = request({ isCurrent: () => listed });
    expect(built.target?.key).toBe(`delete-channel:${GENERAL}`);
    expect(built.target?.isCurrent()).toBe(true);
    listed = false;
    expect(built.target?.isCurrent()).toBe(false);
    expect(built.target?.invalidatedMessage).toBe("This channel was deleted meanwhile.");
  });

  it("deletes when confirmed and carries a refusal back to the dialog", async () => {
    const run = vi.fn(async () => ({ ok: true }) as const);
    await expect(request({ run }).action?.(new AbortController().signal)).resolves.toEqual({ ok: true });
    expect(run).toHaveBeenCalledTimes(1);
    const refused = request({ run: async () => ({ ok: false, message: "No." }) });
    await expect(refused.action?.(new AbortController().signal)).resolves.toEqual({ ok: false, message: "No." });
  });

  it("speaks Turkish", () => {
    const built = request({ copy: trCatalog.spaceManage });
    expect(built.title).toBe("#general silinsin mi?");
    expect(built.confirmLabel).toBe("Kanalı sil");
    const sharing = request({
      copy: trCatalog.spaceManage,
      channel: channel(LOUNGE, "Lounge", "voice"),
      connected: true,
      sharing: true,
    });
    expect(renderToStaticMarkup(<>{sharing.details}</>)).toContain("yayının durur");
  });
});
