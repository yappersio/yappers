// What the lock owner does in the page (test round 1, T30): hides the app behind the lock and closes
// every layer left open, locks after the idle minutes (never while this device is live, issue #133),
// answers Ctrl+L, and answers the call whose Accept was pressed on the lock screen once the password
// unlocked the app.

import { useEffect, useLayoutEffect, useRef } from "react";

import { registerShortcut } from "../../app/shell/shortcuts";
import { layerStack, returnFocus } from "../../shared/ui/overlay/layerStack";
import { appLockStore, type AppLockPhase } from "./appLockStore";
import { createIdleTimer } from "./idleTimer";
import { runAnswerAfterUnlock } from "./lockedCalls";
import { answerAfterUnlock, answerRingNow, liveNow, subscribeLive } from "./lockCallRuntime";
import { isLive } from "./lockedCalls";
import { closeLayersWhileLocked, coverApp, LOCK_ROOT_ID } from "./lockDom";
import { useLockPreferences } from "./lockPreferences";
import { lockByHand, lockNow } from "./lockRuntime";

/** The input that keeps the app awake: any of these in the window restarts the idle period. */
const ACTIVITY_EVENTS = ["pointerdown", "pointermove", "keydown", "wheel", "touchstart"] as const;

/** Whether `element` is one of the app's own (not the body, not the lock screen's). */
function isAppElement(element: unknown): element is HTMLElement {
  return (
    element instanceof HTMLElement &&
    element !== document.body &&
    element.closest(`#${LOCK_ROOT_ID}`) === null
  );
}

/**
 * While `covered`, the app is hidden, every open layer is asked to close and any that opens
 * meanwhile (a deep link, a late dialog) is asked at once, and the focus the app had is put
 * back when the cover lifts. The lock screen takes focus as it mounts, before this runs, so the
 * app's own focus is the one seen last while the app was open.
 */
export function useCoverApp(covered: boolean): void {
  const opener = useRef<HTMLElement | null>(null);
  const lastFocus = useRef<HTMLElement | null>(null);
  const wasCovered = useRef(false);

  // The lock screen takes focus while the commit that shows it is still being applied, before this
  // listener is torn down: only an element of the app is remembered.
  useEffect(() => {
    if (covered) return undefined;
    if (isAppElement(document.activeElement)) lastFocus.current = document.activeElement;
    const remember = (event: FocusEvent) => {
      if (isAppElement(event.target)) lastFocus.current = event.target;
    };
    document.addEventListener("focusin", remember);
    return () => document.removeEventListener("focusin", remember);
  }, [covered]);

  useLayoutEffect(() => {
    if (!covered) return undefined;
    opener.current = lastFocus.current;
    const uncover = coverApp(document);
    const stopGuarding = closeLayersWhileLocked(layerStack);
    // Nothing of the app keeps focus behind the lock (the lock screen has it, when it can).
    if (isAppElement(document.activeElement)) document.activeElement.blur();
    return () => {
      stopGuarding();
      uncover();
    };
  }, [covered]);

  useEffect(() => {
    if (wasCovered.current && !covered) {
      returnFocus(opener.current);
      opener.current = null;
    }
    wasCovered.current = covered;
  }, [covered]);
}

/**
 * Locks after the idle minutes chosen on this device, while a password is set and the app is open.
 * While this device is in a call or streams, the period is held and starts over when that ends.
 */
export function useIdleLock(active: boolean): void {
  const minutes = useLockPreferences((state) => state.preferences.idleMinutes);
  useEffect(() => {
    if (!active || minutes === 0) return undefined;
    const timer = createIdleTimer(
      {
        now: () => Date.now(),
        setTimer: (callback, ms) => window.setTimeout(callback, ms),
        clearTimer: (handle) => window.clearTimeout(handle as number),
      },
      () =>
        void lockNow().then((outcome) => {
          // A lock the backend refused leaves the app open: watch for the next idle period.
          if (outcome === "failed") timer.arm(minutes);
        }),
    );
    timer.arm(minutes);
    const follow = () => timer.hold(isLive(liveNow()));
    follow();
    const stopLive = subscribeLive(follow);
    const activity = () => timer.activity();
    const check = () => timer.check();
    for (const type of ACTIVITY_EVENTS) {
      window.addEventListener(type, activity, { capture: true, passive: true });
    }
    document.addEventListener("visibilitychange", check);
    window.addEventListener("focus", check);
    return () => {
      for (const type of ACTIVITY_EVENTS) window.removeEventListener(type, activity, true);
      document.removeEventListener("visibilitychange", check);
      window.removeEventListener("focus", check);
      stopLive();
      timer.dispose();
    };
  }, [active, minutes]);
}

/** Ctrl+L locks, everywhere (a text field and an open dialog included); without a password it is not taken. */
export function useLockShortcut(): void {
  useEffect(
    () =>
      registerShortcut({
        scope: "shell",
        id: "lock",
        keys: [{ key: "l", ctrl: true }],
        editable: true,
        modal: true,
        run: () => {
          if (appLockStore.getState().status?.passwordSet !== true) return false;
          void lockByHand();
          return true;
        },
      }),
    [],
  );
}

/** The app just unlocked: the ring Accept was pressed on, if any, is answered now. */
export function useAnswerAfterUnlock(phase: AppLockPhase): void {
  const previous = useRef<AppLockPhase>(phase);
  useEffect(() => {
    const before = previous.current;
    previous.current = phase;
    if (phase === "open" && (before === "locked" || before === "sealed")) {
      runAnswerAfterUnlock(answerAfterUnlock, answerRingNow);
    }
  }, [phase]);
}
