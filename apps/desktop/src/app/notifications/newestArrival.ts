// Where a tap on the content-free push hint goes (0.0.1 mobile polish m12). The push carries no
// conversation, on purpose: a tap opens the app, the mailbox fetch brings the messages, and the
// app then opens the conversation of the newest unread one that arrived. The watchers note each
// message they keep quiet as away or catch-up news (`awayNews.ts`); the tap waits until those
// notes settle, bounded, and opens the newest. Nothing arrived: the app stays where it was.

import type { NoticeTarget } from "./noticeTarget";

/** How long the notes must stay quiet before the newest counts as the fetch's newest. */
export const NEWEST_SETTLE_MS = 1_500;
/** The longest a tap waits for its fetch. */
export const NEWEST_WAIT_MS = 15_000;

export interface NewestArrivals {
  /** A message of `target` written at `createdAtMs` arrived while the app was away. */
  note(target: NoticeTarget, createdAtMs: number): void;
  /** A new account run: earlier notes are another run's. */
  reset(): void;
  /** The newest noted conversation once the notes settle, or `null` when none arrived in time. */
  settled(): Promise<NoticeTarget | null>;
}

export interface NewestClock {
  now(): number;
  /** Resolves after `ms`, or earlier when `wake` is called. */
  sleep(ms: number, wake: (resume: () => void) => void): Promise<void>;
}

export function createNewestArrivals(clock: NewestClock): NewestArrivals {
  let newest: { target: NoticeTarget; createdAtMs: number } | null = null;
  let notedAt = 0;
  let wake: (() => void) | null = null;
  return {
    note(target, createdAtMs) {
      if (newest === null || createdAtMs >= newest.createdAtMs) newest = { target, createdAtMs };
      notedAt = clock.now();
      wake?.();
    },
    reset() {
      newest = null;
      notedAt = 0;
    },
    async settled() {
      const deadline = clock.now() + NEWEST_WAIT_MS;
      for (;;) {
        const now = clock.now();
        if (newest !== null && now - notedAt >= NEWEST_SETTLE_MS) return newest.target;
        if (now >= deadline) return newest?.target ?? null;
        // Sleeps until the settle time or the deadline; a new note wakes it to start over.
        const wait = newest === null ? deadline - now : NEWEST_SETTLE_MS - (now - notedAt);
        await clock.sleep(Math.min(wait, deadline - now), (resume) => {
          wake = resume;
        });
        wake = null;
      }
    },
  };
}

function realClock(): NewestClock {
  return {
    now: () => Date.now(),
    sleep: (ms, wake) =>
      new Promise((resolve) => {
        const timer = setTimeout(resolve, ms);
        wake(() => {
          clearTimeout(timer);
          resolve();
        });
      }),
  };
}

/** The app's one tracker: the notification runtime notes, the mobile tap handler waits. */
export const newestArrivals = createNewestArrivals(realClock());
