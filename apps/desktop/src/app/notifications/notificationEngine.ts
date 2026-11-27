// The notification engine (plan slice T5): one run per signed-in account, mounted by the desktop
// shell so it works on every route and while the window is in the background. It listens to the
// backend's `app-state-changed` events and hands their scopes to the watchers -- Space channels,
// direct messages, friend requests, voice presence and the unread badge -- each of which reads what
// changed, decides through `notificationDecision.ts` and delivers here: a sound through
// `notificationSounds.ts`, a system notification through `osNotifier.ts`. A `full` event names no
// scope: after a command nothing came in from outside, but after an overflow or a lag (the backend
// lost track of what changed) the direct and channel watchers look at what they watch, a few at a
// time; the other watchers catch up on the next event of their own.
//
// Everything the engine touches comes in through `NotificationEngineDeps`, so the tests run it on
// fakes; `notificationRuntime.ts` wires the real stores and bridges.

import { coalesceLoad } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { createBadgeWatcher } from "./badgeWatcher";
import { createChannelWatcher } from "./channelWatcher";
import { createThreadWatcher } from "./threadWatcher";
import { createDirectWatcher } from "./directWatcher";
import { createFriendWatcher } from "./friendWatcher";
import { shownNotice, type Attention, type Delivery } from "./notificationDecision";
import type { Notice } from "./notificationText";
import { createVoiceWatcher } from "./voiceWatcher";
import { quietDelivery } from "./awayNews";
import type { NotificationEngineDeps, Watcher, WatcherContext } from "./watcherContext";
import { isAndroidRuntime } from "../../shared/platform/mobileRuntime";
import { isIosRuntime } from "../../shared/platform/iosRuntime";

export interface NotificationEngine {
  /** Starts a run for `accountId`, ending the one before it. */
  start(accountId: string): void;
  /** Ends the run: nothing more is listened to, delivered or shown on the icon. */
  stop(): void;
}

/** Bound OS toasts per window so a flood cannot bury the desktop. */
export const TOAST_LIMIT = 5;
export const TOAST_WINDOW_MS = 5_000;

export function createNotificationEngine(deps: NotificationEngineDeps): NotificationEngine {
  let generation = 0;
  let end: (() => void) | null = null;

  function stop() {
    generation += 1;
    end?.();
    end = null;
  }

  function start(accountId: string) {
    stop();
    const run = generation;
    const active = () => generation === run;
    const toasts: number[] = [];
    const attention = (): Attention => ({
      windowFocused: deps.environment.windowFocused(),
      open: deps.environment.openConversation(),
      locked: deps.environment.appLocked(),
    });

    const context: WatcherContext = {
      accountId,
      startedAtMs: deps.environment.now(),
      deps,
      active,
      preferences: () => deps.preferences.getState().preferences,
      attention,
      deliver(delivery: Delivery | null, notice: Notice | null, event) {
        if (!active()) return;
        // #173: a locked chat's news never enters the bell, but its content-free OS notice and
        // sound still arrive. The host rewrites the notice again and drops a hidden entry's click.
        if (event && deps.emit && notice?.locked !== true) {
          deps.emit(event, delivery, notice);
          return;
        }
        if (delivery === null) return;
        deps.visualNotice?.(accountId);
        if (delivery.sound !== null) deps.sounds.play(delivery.sound);
        if (!delivery.toast || notice === null) return;
        const now = deps.environment.now();
        while (toasts.length > 0 && now - toasts[0] >= TOAST_WINDOW_MS) toasts.shift();
        if (toasts.length >= TOAST_LIMIT) return;
        toasts.push(now);
        // Read again at delivery: the app may have locked while the news was being read.
        const shown = shownNotice(attention(), notice, deps.environment.copy());
        // Mobile keeps only typed IDs in its private receipt while the visible
        // notification remains masked. Desktop's locked notice remains targetless.
        deps.notifier.show(
          (isAndroidRuntime() || isIosRuntime()) && notice.target !== undefined
            ? { ...shown, target: notice.target }
            : shown,
        );
      },
      coalesce: (key, load) => coalesceLoad(deps.queryStore, `notification:${key}`, load),
      messageDelivery(delivery, createdAtMs, arrivedAtMs, target) {
        if (deps.awayNews?.(createdAtMs, arrivedAtMs, context.startedAtMs) !== true) return delivery;
        // What a tap on the content-free push hint opens (`newestArrival.ts`).
        if (delivery !== null) deps.awayArrival?.(target, createdAtMs);
        return quietDelivery(delivery);
      },
    };

    const watchers: Watcher[] = [
      createChannelWatcher(context),
      createThreadWatcher(context),
      createDirectWatcher(context),
      createFriendWatcher(context),
      createVoiceWatcher(context),
      createBadgeWatcher(context),
    ];
    const stops = watchers.map((watcher) => watcher.start());
    let unlisten: (() => void) | null = null;
    void deps
      .listen((event) => {
        if (!active()) return;
        // An event of another account is not this run's; one without an account is process-wide.
        if (event.accountId !== null && event.accountId !== accountId) return;
        for (const watcher of watchers) {
          watcher.scopes?.(event.scopes);
          if (event.full && event.fullCause !== "command") watcher.full?.();
        }
      })
      .then(
        (stopListening) => {
          if (active()) unlisten = stopListening;
          else stopListening();
        },
        () => undefined,
      );
    end = () => {
      for (const stopWatcher of stops) stopWatcher();
      unlisten?.();
    };
  }

  return { start, stop };
}
