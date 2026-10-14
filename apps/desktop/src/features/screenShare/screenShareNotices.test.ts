import { describe, expect, it, vi } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";

import {
  createNoticeDesk,
  shareEndedNotice,
  shareFailureText,
  shareLoweredNotice,
  watchEndedNotice,
  watchFailureText,
  type ScreenShareNotice,
} from "./screenShareNotices";
import type { ShareControllerState, ShareEndedReason } from "./shareController";
import type { WatchEndedReason, WatchState } from "./watchController";

const text = enCatalog.screenShare;

const SHARE_IDLE: ShareControllerState = {
  phase: "idle",
  surface: null,
  quality: null,
  generation: null,
  encoding: null,
  viewers: [],
  notice: null,
  ended: null,
  changing: false,
  preview: null,
  sound: false,
  soundAvailable: false,
};

const WATCH_IDLE: WatchState = {
  phase: "idle",
  sharer: null,
  session: 0,
  info: null,
  playing: false,
  size: null,
  notice: null,
  video: true,
  ended: null,
};

const AIKO = { accountId: "account-aiko", deviceId: "device-aiko" };

function desk(options: { locked?: boolean; stage?: boolean } = {}) {
  const shown: ScreenShareNotice[] = [];
  const state = { locked: options.locked ?? false, stage: options.stage ?? false };
  const notices = createNoticeDesk({
    text: () => text,
    show: (notice) => shown.push(notice),
    locked: () => state.locked,
    stageShown: () => state.stage,
  });
  // The desk opens on the state as it is.
  notices.observe(SHARE_IDLE, WATCH_IDLE);
  return { notices, shown, state };
}

describe("what a share that ended tells", () => {
  it.each<ShareEndedReason>(["listen_standing", "app_locked", "source_closed", "encoder_failed"])(
    "tells %s in plain words",
    (reason) => {
      const notice = shareEndedNotice(text, reason);
      expect(notice?.tone).toBe("warning");
      expect(notice?.title.length).toBeGreaterThan(10);
      expect(notice?.key).toBe(`share-ended:${reason}`);
    },
  );

  it("says nothing of a stop by the person or of a call that ended", () => {
    expect(shareEndedNotice(text, "stopped")).toBeNull();
    expect(shareEndedNotice(text, "call_left")).toBeNull();
  });

  it("says a Listen standing can't stream, and the window closing stops the stream", () => {
    expect(shareEndedNotice(text, "listen_standing")?.title).toBe(
      "Your channel access does not allow sharing. Ask an admin for speaking access.",
    );
    expect(shareEndedNotice(text, "source_closed")?.title).toContain("shared window closed");
    expect(shareEndedNotice(text, "app_locked")?.title).toContain("Yappers locked");
  });
});

describe("what a watch that ended tells", () => {
  const reasons: WatchEndedReason[] = [
    "stream_ended",
    "full",
    "not_live",
    "unsupported_codec",
    "unavailable",
    "link_lost",
    "blocked",
    "app_locked",
    "decode_failed",
  ];

  it.each(reasons)("tells %s, in English and in Turkish", (reason) => {
    const english = watchEndedNotice(text, reason);
    const turkish = watchEndedNotice(trCatalog.screenShare, reason);
    expect(english.title.length).toBeGreaterThan(5);
    expect(turkish.title.length).toBeGreaterThan(5);
    expect(turkish.title).not.toBe(english.title);
  });

  it("uses the words of the design for the ones it names", () => {
    expect(watchEndedNotice(text, "stream_ended").title).toBe("The stream ended. Choose an active share to watch.");
    expect(watchEndedNotice(text, "not_live").title).toBe("The stream ended. Choose an active share to watch.");
    expect(watchEndedNotice(text, "full").title).toContain("This stream is full");
    expect(watchEndedNotice(text, "unsupported_codec").title).toBe(
      "This device cannot play the stream's video format. Use a device that supports it.",
    );
    expect(text.viewerNotice("reconnecting")).toBe("Reconnecting to the stream\u2026");
    expect(text.viewerNotice("catching_up")).toBe("Poor connection: catching up");
  });

  it("is quiet when a stream simply ended, and a warning when something went wrong", () => {
    expect(watchEndedNotice(text, "stream_ended").tone).toBe("info");
    expect(watchEndedNotice(text, "unavailable").tone).toBe("warning");
  });
});

describe("the lowered-quality notices and the refusals", () => {
  it("says the design's words for a slow upload and for the relay budget", () => {
    expect(shareLoweredNotice(text, "slow_upload").title).toBe(
      "Your connection is slow: quality lowered",
    );
    expect(shareLoweredNotice(text, "relay_budget").title).toBe(
      "Relayed viewers are limited: quality lowered",
    );
  });

  it("explains a refused start and stays silent for a busy or cancelled one", () => {
    expect(shareFailureText(text, { reason: "busy" })).toBeNull();
    expect(shareFailureText(text, { reason: "cancelled" })).toBeNull();
    expect(shareFailureText(text, { reason: "unsupported" })).toContain("lower");
    expect(
      shareFailureText(text, { reason: "capture_failed", name: "NotReadableError" }),
    ).toContain("privacy settings");
    expect(
      shareFailureText(text, { reason: "backend", code: "screen_share_no_speak_standing" }),
    ).toBe("Your channel access does not allow sharing. Ask an admin for speaking access.");
    expect(
      shareFailureText(text, { reason: "backend", code: "screen_share_not_in_call" }),
    ).toContain("Join a call");
    expect(shareFailureText(text, { reason: "backend", code: "something_new" })).toContain(
      "Try again",
    );
  });

  it("explains a refused watch and stays silent for one the person took back", () => {
    expect(watchFailureText(text, { reason: "cancelled" })).toBeNull();
    expect(watchFailureText(text, { reason: "backend", code: "screen_share_blocked" })).toContain(
      "blocked",
    );
    expect(
      watchFailureText(text, { reason: "backend", code: "screen_share_sharer_unreachable" }),
    ).toContain("cannot be reached");
    expect(
      watchFailureText(text, { reason: "backend", code: "screen_share_own_stream" }),
    ).toContain("your own");
    expect(watchFailureText(text, { reason: "backend", code: "nothing_known" })).toContain(
      "Detail code: nothing_known",
    );
  });
});

describe("the notice desk", () => {
  it("raises a blocked sound with a button to System Settings (R04)", () => {
    const { notices, shown } = desk();
    notices.observe(
      { ...SHARE_IDLE, notice: { kind: "sound_blocked" as const, seq: 1 } },
      WATCH_IDLE,
    );
    expect(shown).toEqual([
      {
        tone: "warning",
        title: text.soundBlocked,
        key: "share-sound-blocked",
        openSettings: text.openSettings,
      },
    ]);
    expect(trCatalog.screenShare.soundBlocked).toContain("Sistem Ayarları");
  });

  it("raises one toast per lowered-quality notice, however often the state is read", () => {
    const { notices, shown } = desk();
    const lowered = { ...SHARE_IDLE, notice: { kind: "slow_upload" as const, seq: 1 } };
    notices.observe(lowered, WATCH_IDLE);
    notices.observe({ ...lowered }, WATCH_IDLE);
    notices.observe({ ...lowered, viewers: [AIKO] }, WATCH_IDLE);
    expect(shown.map((notice) => notice.key)).toEqual(["share-lowered:slow_upload"]);
    notices.observe(
      { ...SHARE_IDLE, notice: { kind: "slow_upload" as const, seq: 2 } },
      WATCH_IDLE,
    );
    notices.observe(
      { ...SHARE_IDLE, notice: { kind: "relay_budget" as const, seq: 3 } },
      WATCH_IDLE,
    );
    expect(shown.map((notice) => notice.key)).toEqual([
      "share-lowered:slow_upload",
      "share-lowered:slow_upload",
      "share-lowered:relay_budget",
    ]);
  });

  it("does not tell a notice that was already there when it opened", () => {
    const shown: ScreenShareNotice[] = [];
    const notices = createNoticeDesk({
      text: () => text,
      show: (notice) => shown.push(notice),
      locked: () => false,
      stageShown: () => false,
    });
    notices.observe(
      {
        ...SHARE_IDLE,
        notice: { kind: "slow_upload", seq: 4 },
        ended: { reason: "source_closed" },
      },
      { ...WATCH_IDLE, ended: { sharer: AIKO, reason: "full", seq: 2 } },
    );
    expect(shown).toEqual([]);
  });

  it("tells why a share ended once, and nothing for a stop by the person", () => {
    const { notices, shown } = desk();
    const ended = { reason: "source_closed" as const };
    notices.observe({ ...SHARE_IDLE, ended }, WATCH_IDLE);
    notices.observe({ ...SHARE_IDLE, ended }, WATCH_IDLE);
    notices.observe(SHARE_IDLE, WATCH_IDLE);
    notices.observe({ ...SHARE_IDLE, ended: { reason: "call_left" } }, WATCH_IDLE);
    expect(shown.map((notice) => notice.key)).toEqual(["share-ended:source_closed"]);
  });

  it("leaves a watch's ending to the stage while a stage shows, and tells it when none does", () => {
    const { notices, shown, state } = desk({ stage: true });
    const ended = { sharer: AIKO, reason: "stream_ended" as const, seq: 1 };
    notices.observe(SHARE_IDLE, { ...WATCH_IDLE, ended });
    expect(shown).toEqual([]);
    state.stage = false;
    notices.observe(SHARE_IDLE, { ...WATCH_IDLE, ended: { ...ended, reason: "full", seq: 2 } });
    expect(shown.map((notice) => notice.key)).toEqual(["watch-ended:full"]);
    notices.observe(SHARE_IDLE, { ...WATCH_IDLE, ended: { ...ended, reason: "full", seq: 2 } });
    expect(shown).toHaveLength(1);
  });

  it("tells the app lock's ending even where a stage shows", () => {
    const { notices, shown } = desk({ stage: true });
    notices.observe(SHARE_IDLE, {
      ...WATCH_IDLE,
      ended: { sharer: AIKO, reason: "app_locked", seq: 1 },
    });
    expect(shown.map((notice) => notice.key)).toEqual(["watch-ended:app_locked"]);
  });

  it("holds every notice while the app is locked and tells them, oldest first, after the unlock", () => {
    const { notices, shown, state } = desk({ locked: true });
    notices.observe({ ...SHARE_IDLE, ended: { reason: "app_locked" } }, WATCH_IDLE);
    notices.observe(SHARE_IDLE, {
      ...WATCH_IDLE,
      ended: { sharer: AIKO, reason: "app_locked", seq: 1 },
    });
    notices.observe(
      { ...SHARE_IDLE, notice: { kind: "slow_upload", seq: 1 } },
      { ...WATCH_IDLE, ended: { sharer: AIKO, reason: "app_locked", seq: 1 } },
    );
    expect(shown).toEqual([]);
    state.locked = false;
    notices.lockChanged();
    expect(shown.map((notice) => notice.key)).toEqual([
      "share-ended:app_locked",
      "watch-ended:app_locked",
      "share-lowered:slow_upload",
    ]);
    notices.lockChanged();
    expect(shown).toHaveLength(3);
  });

  it("keeps one held notice per key, the newest", () => {
    const { notices, shown, state } = desk({ locked: true });
    for (const seq of [1, 2, 3]) {
      notices.observe({ ...SHARE_IDLE, notice: { kind: "slow_upload", seq } }, WATCH_IDLE);
    }
    state.locked = false;
    notices.lockChanged();
    expect(shown).toHaveLength(1);
  });

  it("waits with the lock still on when the lock event comes early", () => {
    const show = vi.fn();
    const notices = createNoticeDesk({
      text: () => text,
      show,
      locked: () => true,
      stageShown: () => false,
    });
    notices.observe(SHARE_IDLE, WATCH_IDLE);
    notices.observe({ ...SHARE_IDLE, ended: { reason: "encoder_failed" } }, WATCH_IDLE);
    notices.lockChanged();
    expect(show).not.toHaveBeenCalled();
  });
});
