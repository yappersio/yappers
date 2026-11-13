import { describe, expect, it, vi } from "vitest";

import type { ScopedChannelSummary, ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import type { ScopedVoiceState } from "../../bridge/scopedVoiceBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import { SCOPED_SPACE_LIST_KEY, scopedChannelsKey } from "../scopedSpaces/scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "../scopedSpaces/scopedSpaceQueryStore";
import {
  createScopedVoiceStore,
  nextScopedVoiceGeneration,
} from "../scopedSpaces/scopedVoiceStore";
import { DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE } from "../scopedSpaces/scopedVoiceKeyBinding";

import { voiceLossReason, voiceLossText, watchVoiceLoss } from "./voiceLossNotice";

const SPACE = "1".repeat(64);
const LOUNGE = "2".repeat(64);
const STAGE = "3".repeat(64);

function voiceIn(
  channelId: string | null,
  notice: ScopedVoiceState["call"]["notice"] = null,
): ScopedVoiceState {
  return {
    channel:
      channelId === null ? null : { spaceId: SPACE, channelId, muted: false, deafened: false },
    mediaActive: channelId !== null,
    mediaError: null,
    call: { forwarded: false, relayingFor: 0, notice },
  } as ScopedVoiceState;
}

function harness() {
  const store = createScopedVoiceStore();
  store.getState().activateAccount("acc-1", DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE);
  const queryStore = createScopedSpaceQueryStore();
  const notices: { tone: string; title: string; dedupeKey: string }[] = [];

  const setSpaces = (spaces: { spaceId: string; name: string }[], status: "ready" | "error") =>
    queryStore.getState().replace(SCOPED_SPACE_LIST_KEY, {
      kind: "spaceList",
      status,
      spaces: spaces as ScopedSpaceSummary[],
      syncing: [],
      requestGeneration: 1,
      errorCode: null,
    });
  const setChannels = (
    channels: { channelId: string; name: string }[],
    status: "ready" | "error",
  ) =>
    queryStore.getState().replace(scopedChannelsKey(SPACE), {
      kind: "channels",
      spaceId: SPACE,
      status,
      channels: channels as ScopedChannelSummary[],
      categories: [],
      requestGeneration: 1,
      errorCode: null,
    });
  setSpaces([{ spaceId: SPACE, name: "Tokyo Crew" }], "ready");
  setChannels(
    [
      { channelId: LOUNGE, name: "Lounge" },
      { channelId: STAGE, name: "Stage" },
    ],
    "ready",
  );

  /** What the lists say once they are read again, set by each test. */
  let afterRefresh: () => void = () => {};
  const refresh = vi.fn(async () => afterRefresh());
  const stop = watchVoiceLoss({
    store,
    queryStore,
    refresh,
    messages: () => enCatalog,
    notify: (notice) => notices.push(notice),
  });
  const backend = (voice: ScopedVoiceState) =>
    store.getState().applyVoice(nextScopedVoiceGeneration(), voice);

  return {
    store,
    notices,
    refresh,
    stop,
    setSpaces,
    setChannels,
    backend,
    afterRefresh(change: () => void) {
      afterRefresh = change;
    },
    settle: () => new Promise<void>((resolve) => setTimeout(resolve, 0)),
  };
}

describe("why a voice call ended", () => {
  it("names the Space when it is no longer listed, then the channel, else only that it ended", () => {
    expect(voiceLossReason({ spaceListed: false, channelListed: true })).toBe("space");
    expect(voiceLossReason({ spaceListed: false, channelListed: false })).toBe("space");
    expect(voiceLossReason({ spaceListed: true, channelListed: false })).toBe("channel");
    expect(voiceLossReason({ spaceListed: true, channelListed: true })).toBe("ended");
    expect(voiceLossReason({ spaceListed: null, channelListed: null })).toBe("ended");
    expect(voiceLossReason({ spaceListed: true, channelListed: null })).toBe("ended");
  });

  it("says it in the wording of each reason, and plainly for a channel it never had the name of", () => {
    const names = { channel: "Lounge", space: "Tokyo Crew" };
    const text = enCatalog.calls;
    expect(voiceLossText(text, "space", names)).toBe(
      "The voice call in Lounge ended: you're no longer in Tokyo Crew.",
    );
    expect(voiceLossText(text, "channel", names)).toBe(
      "The voice call in Lounge ended: the channel is no longer available.",
    );
    expect(voiceLossText(text, "ended", names)).toBe("The voice call in Lounge ended.");
    expect(voiceLossText(text, "space", { channel: "Lounge", space: null })).toBe(
      "The voice call in Lounge ended.",
    );
    expect(voiceLossText(text, "channel", { channel: null, space: "Tokyo Crew" })).toBe(
      "The voice call ended.",
    );
    expect(voiceLossText(trCatalog.calls, "space", names)).toContain("Tokyo Crew");
  });
});

describe("watchVoiceLoss", () => {
  it("tells the person they were removed from the Space (left, kicked, banned or deleted)", async () => {
    const h = harness();
    h.backend(voiceIn(LOUNGE));
    // The backend drops the device; the lists read again no longer hold the Space.
    h.afterRefresh(() => {
      h.setSpaces([], "ready");
      h.setChannels([], "error");
    });

    h.backend(voiceIn(null));
    await h.settle();

    expect(h.refresh).toHaveBeenCalledWith(SPACE);
    expect(h.notices).toEqual([
      {
        tone: "warning",
        title: "The voice call in Lounge ended: you're no longer in Tokyo Crew.",
        dedupeKey: `voice-lost:${SPACE}:${LOUNGE}`,
      },
    ]);
  });

  it("tells the person their channel is gone (deleted, or access taken)", async () => {
    const h = harness();
    h.backend(voiceIn(LOUNGE));
    h.afterRefresh(() => h.setChannels([{ channelId: STAGE, name: "Stage" }], "ready"));

    h.backend(voiceIn(null));
    await h.settle();

    expect(h.notices.map((notice) => notice.title)).toEqual([
      "The voice call in Lounge ended: the channel is no longer available.",
    ]);
  });

  it("says only that the call ended when the lists cannot say why", async () => {
    const h = harness();
    h.backend(voiceIn(LOUNGE));
    h.afterRefresh(() => {
      h.setSpaces([], "error");
      h.setChannels([], "error");
    });

    h.backend(voiceIn(null));
    await h.settle();

    expect(h.notices.map((notice) => notice.title)).toEqual(["The voice call in Lounge ended."]);
  });

  it("keeps the names it had while the device was in the channel", async () => {
    const h = harness();
    h.backend(voiceIn(LOUNGE));
    // The lists lose the channel before the voice state says the device left it.
    h.setChannels([{ channelId: STAGE, name: "Stage" }], "ready");
    h.setSpaces([], "ready");

    h.backend(voiceIn(null));
    await h.settle();

    expect(h.notices.map((notice) => notice.title)).toEqual([
      "The voice call in Lounge ended: you're no longer in Tokyo Crew.",
    ]);
  });

  it("names a call ended after its links stayed down, without reading the lists again", async () => {
    const h = harness();
    h.backend(voiceIn(LOUNGE));
    h.backend(voiceIn(null, "connection_lost"));
    h.backend(voiceIn(null, "connection_lost"));
    await h.settle();

    expect(h.refresh).not.toHaveBeenCalled();
    expect(h.notices.map((notice) => notice.title)).toEqual(["Call ended: connection lost"]);
    expect(h.notices[0]?.dedupeKey).toBe(`voice-connection-lost:${SPACE}:${LOUNGE}`);
    expect(trCatalog.calls.noticeVoiceConnectionLost).toBe("Arama bitti: bağlantı koptu");
  });

  it("tells nothing of a leave the person made", async () => {
    const h = harness();
    h.backend(voiceIn(LOUNGE));
    h.store.getState().begin("leave");
    h.backend(voiceIn(null));
    h.store.getState().finish(null);
    await h.settle();

    expect(h.notices).toEqual([]);
    expect(h.refresh).not.toHaveBeenCalled();
  });

  it("tells nothing of a move to another channel, or of a join that ended in none", async () => {
    const h = harness();
    h.backend(voiceIn(LOUNGE));
    h.store.getState().begin("join", STAGE);
    h.backend(voiceIn(STAGE));
    h.store.getState().finish(null);
    h.store.getState().begin("join", LOUNGE);
    h.backend(voiceIn(null));
    h.store.getState().finish("scoped_rejected");
    await h.settle();

    expect(h.notices).toEqual([]);
  });

  it("tells each loss once, and a loss again after the device joined again", async () => {
    const h = harness();
    h.backend(voiceIn(LOUNGE));
    h.backend(voiceIn(null));
    h.backend(voiceIn(null));
    await h.settle();
    expect(h.notices).toHaveLength(1);

    h.backend(voiceIn(STAGE));
    h.backend(voiceIn(null));
    await h.settle();
    expect(h.notices.map((notice) => notice.dedupeKey)).toEqual([
      `voice-lost:${SPACE}:${LOUNGE}`,
      `voice-lost:${SPACE}:${STAGE}`,
    ]);
  });

  it("says nothing before the first channel, and nothing after it is stopped", async () => {
    const h = harness();
    h.backend(voiceIn(null));
    await h.settle();
    expect(h.notices).toEqual([]);

    h.backend(voiceIn(LOUNGE));
    h.stop();
    h.backend(voiceIn(null));
    await h.settle();
    expect(h.notices).toEqual([]);
  });

  it("does not tell a loss that a stop overtook while the lists were read", async () => {
    const h = harness();
    h.backend(voiceIn(LOUNGE));
    h.afterRefresh(() => h.stop());

    h.backend(voiceIn(null));
    await h.settle();

    expect(h.notices).toEqual([]);
  });
});
