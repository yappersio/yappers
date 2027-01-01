// What a screen share tells the person, and when (T13, SS5 and SS6; `docs/design/screen-share.md`,
// "Notices"). Pure of React and of the controllers: the words come from the catalog handed in, and
// the desk is told what the controllers' states are.
//
//   - A share or a watch that ended for a reason worth knowing is told once: a stop by the person
//     and a call that ended are not news (`shareEndedNotice`, `watchEndedNotice`).
//   - A native share's "no sound reaches your viewers" comes with a `seq` that grows with each;
//     the desk raises one toast per `seq`, however often the state is read, with a button to
//     System Settings. The sharer's "quality lowered" notices raise none: the LIVE badge's dot
//     says how the stream is doing (`streamHealth.ts`).
//   - A watch's ending shows on the stage while a stage shows; only when none does, a toast tells
//     it. The app lock is the exception: it stops the share and the watch behind the lock screen,
//     so it is told after the unlock, whichever stage shows.
//   - While the app is locked nothing is raised; the notices wait and come together, oldest first,
//     once it opens.

import type { MessageCatalog } from "../../i18n/types";

import type { ShareFailure, ShareControllerState, ShareEndedReason } from "./shareController";
import type {
  MediaEndedReason, MediaEntryState, MediaWantResult,
} from "./watchController";

type Text = MessageCatalog["screenShare"];

export interface ScreenShareNotice {
  tone: "info" | "warning";
  title: string;
  /** A notice with the same key while one waits or shows replaces it. */
  key: string;
  /** The notice offers to open where macOS allows Hub to record (its button's label). */
  openSettings?: string;
}

/** The sharer's ending as a notice; `null` for a stop by the person and for a call that ended. */
export function shareEndedNotice(text: Text, reason: ShareEndedReason): ScreenShareNotice | null {
  if (reason === "stopped" || reason === "call_left") return null;
  return { tone: "warning", title: text.shareEnded(reason), key: `share-ended:${reason}` };
}

/** The viewer's ending as a notice. */
export function watchEndedNotice(text: Text, reason: MediaEndedReason): ScreenShareNotice {
  return {
    tone: reason === "stream_ended" || reason === "not_live" ? "info" : "warning",
    title: text.watchEnded(reason),
    key: `watch-ended:${reason}`,
  };
}

/** The share's sound heard nothing while other apps played (macOS). */
export function soundBlockedNotice(text: Text): ScreenShareNotice {
  return {
    tone: "warning",
    title: text.soundBlocked,
    key: "share-sound-blocked",
    openSettings: text.openSettings,
  };
}

/** Why going live, or changing a live share, did not happen; `null` when it is no news. */
export function shareFailureText(text: Text, failure: ShareFailure): string | null {
  switch (failure.reason) {
    case "busy":
    case "cancelled":
      return null;
    case "unsupported":
      return text.startFailure("unsupported", "");
    case "capture_failed":
      return text.startFailure("capture_failed", failure.name);
    case "capture_denied":
      return text.captureDenied;
    case "backend":
      return text.startFailure("backend", failure.code);
  }
}

/** Why a watch did not start; `null` when the person took it back themselves. */
export function watchFailureText(text: Text, failure: MediaWantResult): string | null {
  if (failure.ok || failure.reason === "cancelled") return null;
  return text.watchFailure(failure.code);
}

// -- The desk -------------------------------------------------------------------------------------

export interface NoticeDeskDependencies {
  text(): Text;
  show(notice: ScreenShareNotice): void;
  /** The app lock covers the app: nothing shows. */
  locked(): boolean;
  /** A stream stage shows and tells a watch's ending itself. */
  stageShown(): boolean;
}

export interface NoticeDesk {
  /** The controllers' states as they are now; call at every change. */
  observe(share: ShareControllerState, entries: readonly MediaEntryState[]): void;
  /** The lock changed: notices that waited come out once it is open. */
  lockChanged(): void;
}

export function createNoticeDesk(dependencies: NoticeDeskDependencies): NoticeDesk {
  let started = false;
  let lastNoticeSeq = 0;
  let lastShareEnded: ShareControllerState["ended"] = null;
  const lastWatchEnded = new Map<string, number>();
  let waiting: ScreenShareNotice[] = [];

  const raise = (notice: ScreenShareNotice) => {
    if (dependencies.locked()) {
      waiting = [...waiting.filter((held) => held.key !== notice.key), notice];
      return;
    }
    dependencies.show(notice);
  };

  const flush = () => {
    if (dependencies.locked() || waiting.length === 0) return;
    const held = waiting;
    waiting = [];
    for (const notice of held) dependencies.show(notice);
  };

  return {
    observe(share, entries) {
      const text = dependencies.text();
      if (!started) {
        // What was already there when the desk opened was told before, or is no news.
        started = true;
        lastNoticeSeq = share.notice?.seq ?? 0;
        lastShareEnded = share.ended;
        for (const entry of entries) {
          if (entry.ended !== null) lastWatchEnded.set(entry.key, entry.ended.seq);
        }
        return;
      }
      if (share.notice !== null && share.notice.seq !== lastNoticeSeq) {
        lastNoticeSeq = share.notice.seq;
        if (share.notice.kind === "sound_blocked") raise(soundBlockedNotice(text));
      }
      if (share.ended !== lastShareEnded) {
        lastShareEnded = share.ended;
        const notice = share.ended === null ? null : shareEndedNotice(text, share.ended.reason);
        if (notice !== null) raise(notice);
      }
      for (const entry of entries) {
        if (entry.ended === null || entry.ended.quiet) continue;
        if (lastWatchEnded.get(entry.key) === entry.ended.seq) continue;
        lastWatchEnded.set(entry.key, entry.ended.seq);
        if (entry.ended.reason === "app_locked" || !dependencies.stageShown()) {
          raise(watchEndedNotice(text, entry.ended.reason));
        }
      }
      flush();
    },
    lockChanged: flush,
  };
}
