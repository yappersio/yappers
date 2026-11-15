// The lock on the real app (test round 1, T30): the store, the bridge, the toast deck and the
// shared idle timeout wired into the lock's pure parts. The only module that knows the concrete
// singletons; components and shortcuts reach the lock through it.

import {
  followAppLock,
  getAppLockStatus,
  lockApp,
  removeAppPassword,
  setAppPassword,
  unlockApp,
} from "../../bridge/appLockBridge";
import { toast } from "../../shared/ui/overlay/toast";
import { requestConfirm } from "../../shared/ui/overlay/useConfirm";
import { armedTriggers } from "../deadhand/deadhandModel";
import { deadhandStore } from "../deadhand/deadhandStore";
import { chatLockStore } from "../chatLock/chatLockStore";
import { createAppPasswordFlow } from "./appPasswordFlow";
import { startAppLockFollower, type AppLockFollower } from "./appLockFollower";
import { appLockCovers, appLockStore } from "./appLockStore";
import { createLockAction, createLockByHand } from "./lockAction";
import { endOwnStream, liveNow } from "./lockCallRuntime";
import { chatLockCopy, lockCopy } from "./lockCopy";
import { createUnlockController } from "./unlockController";

let follower: AppLockFollower | null = null;

/** Starts following the backend's lock into the store; returns the stop. Idempotent per owner. */
export function startAppLock(): () => void {
  follower?.stop();
  const started = startAppLockFollower({
    store: appLockStore,
    follow: followAppLock,
    read: getAppLockStatus,
    setTimer: (callback, ms) => window.setTimeout(callback, ms),
    clearTimer: (handle) => window.clearTimeout(handle as number),
  });
  follower = started;
  return () => {
    started.stop();
    if (follower === started) follower = null;
  };
}

/** Reads the status again: the retry button, and a refusal that said the lock state changed. */
export function refreshAppLockStatus(): void {
  void follower?.refresh();
}

/** Locks the app when a password is set; a press racing another is one lock. */
export const lockNow = createLockAction({
  status: () => appLockStore.getState().status,
  lock: lockApp,
  applyStatus: (status) => appLockStore.getState().apply(status),
  refreshStatus: refreshAppLockStatus,
  notifyFailure: () => void toast.show({ tone: "warning", title: lockCopy().lockFailed }),
});

/** The lock button, Ctrl+L and Settings' Lock now: asks first while this device streams. */
export const lockByHand = createLockByHand({
  lock: lockNow,
  status: () => appLockStore.getState().status,
  live: liveNow,
  confirm: requestConfirm,
  question: ({ stream, inCall }) => {
    const text = lockCopy().liveConfirm;
    return {
      title: text.title,
      description: text.description(stream, inCall),
      confirmLabel: text.action,
      tone: "danger",
    };
  },
  endStream: endOwnStream,
});

/** The password prompt's state, shared by the lock screen and the startup prompt. */
export const unlockController = createUnlockController({
  unlock: unlockApp,
  now: () => Date.now(),
  applyStatus: (status) => appLockStore.getState().apply(status),
  refreshStatus: refreshAppLockStatus,
  stillLocked: () => appLockCovers(),
});

/** Setting, changing and removing the password from Settings; removing asks through the shared confirm. */
export const appPasswordFlow = createAppPasswordFlow({
  status: () => appLockStore.getState().status,
  set: setAppPassword,
  remove: removeAppPassword,
  applyStatus: (status) => appLockStore.getState().apply(status),
  refreshStatus: refreshAppLockStatus,
  confirm: requestConfirm,
  text: lockCopy,
  now: () => Date.now(),
  armedTriggers: () => armedTriggers(deadhandStore.getState().status),
  chatLockWarning: () => {
    const status = chatLockStore.getState().status;
    return status !== null && !status.deviceAuth && status.locked.length > 0
      ? chatLockCopy().removePasswordConfirm
      : null;
  },
});
