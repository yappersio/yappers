import { describe, expect, it } from "vitest";

import type { ScopedChannelSummary, ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import type { ScopedVoiceState } from "../../bridge/scopedVoiceBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { createNoticeDesk } from "../screenShare/screenShareNotices";
import { screenPublisher } from "../screenShare/publishers";
import type { ShareControllerState } from "../screenShare/shareController";
import { watchController, type WatchState } from "../screenShare/watchController";
import { SCOPED_SPACE_LIST_KEY, scopedChannelsKey } from "../scopedSpaces/scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "../scopedSpaces/scopedSpaceQueryStore";
import { DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE } from "../scopedSpaces/scopedVoiceKeyBinding";
import {
  createScopedVoiceStore,
  nextScopedVoiceGeneration,
} from "../scopedSpaces/scopedVoiceStore";

import { watchVoiceLoss } from "./voiceLossNotice";

// The last UI step (owner, 2026-09-29): a conflicting state resolves predictably, with a notice.
// Someone who is kicked, or whose Space is deleted, while they share their screen in its call loses
// two things at once: the call, which the voice notice tells, and the share, which the share's own
// desk keeps silent since the call ending is what ended it. The person hears it once.

const SPACE = "1".repeat(64);
const LOUNGE = "2".repeat(64);

// The controllers' own idle states, so a field they gain later needs no change here.
const SHARE_LIVE: ShareControllerState = {
  ...screenPublisher.getState(),
  phase: "live",
  generation: "1",
};
const SHARE_ENDED_WITH_THE_CALL: ShareControllerState = {
  ...SHARE_LIVE,
  phase: "idle",
  ended: { reason: "call_left" },
};
const WATCH_IDLE: WatchState = watchController.getState();

function voiceIn(channelId: string | null): ScopedVoiceState {
  return {
    channel:
      channelId === null ? null : { spaceId: SPACE, channelId, muted: false, deafened: false },
    mediaActive: channelId !== null,
    mediaError: null,
    call: { forwarded: false, relayingFor: 0, notice: null },
  } as ScopedVoiceState;
}

function harness() {
  const said: string[] = [];
  const store = createScopedVoiceStore();
  store.getState().activateAccount("acc-1", DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE);
  const queryStore = createScopedSpaceQueryStore();
  const setLists = (space: boolean) => {
    queryStore.getState().replace(SCOPED_SPACE_LIST_KEY, {
      kind: "spaceList",
      status: "ready",
      spaces: (space ? [{ spaceId: SPACE, name: "Tokyo Crew" }] : []) as ScopedSpaceSummary[],
      syncing: [],
      requestGeneration: 1,
      errorCode: null,
    });
    queryStore.getState().replace(scopedChannelsKey(SPACE), {
      kind: "channels",
      spaceId: SPACE,
      status: space ? "ready" : "error",
      channels: (space ? [{ channelId: LOUNGE, name: "Lounge" }] : []) as ScopedChannelSummary[],
      categories: [],
      requestGeneration: 1,
      errorCode: null,
    });
  };
  setLists(true);
  const desk = createNoticeDesk({
    text: () => enCatalog.screenShare,
    show: (notice) => said.push(notice.title),
    locked: () => false,
    stageShown: () => false,
  });
  desk.observe(SHARE_LIVE, WATCH_IDLE);
  const stop = watchVoiceLoss({
    store,
    queryStore,
    refresh: async () => setLists(false),
    messages: () => enCatalog,
    notify: (notice) => said.push(notice.title),
  });
  const apply = (voice: ScopedVoiceState) =>
    store.getState().applyVoice(nextScopedVoiceGeneration(), voice);
  return {
    said,
    store,
    stop,
    desk,
    apply,
    settle: () => new Promise<void>((resolve) => setTimeout(resolve, 0)),
  };
}

describe("a call that ends under the person's own screen share", () => {
  it("is told once, by the voice notice, when the person is removed from the Space", async () => {
    const h = harness();
    h.apply(voiceIn(LOUNGE));
    // The backend drops the device from the call and ends the share with it.
    h.apply(voiceIn(null));
    h.desk.observe(SHARE_ENDED_WITH_THE_CALL, WATCH_IDLE);
    await h.settle();
    expect(h.said).toEqual(["The voice call in Lounge ended: you're no longer in Tokyo Crew."]);
    h.stop();
  });

  it("stays quiet about the share when the person leaves the call themselves", async () => {
    const h = harness();
    h.apply(voiceIn(LOUNGE));
    h.desk.observe(SHARE_LIVE, WATCH_IDLE);
    // The person's own leave stops the share first, then leaves (the call arbiter's order).
    h.desk.observe({ ...SHARE_LIVE, phase: "idle", ended: null }, WATCH_IDLE);
    h.store.getState().begin("leave");
    h.apply(voiceIn(null));
    h.store.getState().finish(null);
    await h.settle();
    expect(h.said).toEqual([]);
    h.stop();
  });
});
