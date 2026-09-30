// The deadhand on the real app (test round 1, T44): the store, the bridges, the confirmation, the
// window and the toast deck wired into the deadhand's pure parts. The only module that knows the
// concrete singletons; components and the lock layer reach the deadhand through it.

import { appLockStore } from "../lock/appLockStore";
import { createUnlockController } from "../lock/unlockController";
import { lockCopy } from "../lock/lockCopy";
import { refreshAppLockStatus } from "../lock/lockRuntime";
import {
  readScopedVoiceShortcutPreference,
  scopedVoiceAccelerator,
} from "../scopedSpaces/scopedVoiceKeyBinding";
import {
  followDeadhand,
  getDeadhandStatus,
  panicWipe,
  registerPanicShortcut,
  setDuressPassword,
  setInactivityTimer,
  setPanicShortcut,
  unregisterPanicShortcut,
} from "../../bridge/deadhandBridge";
import { hideWindowToTray, summonWindow } from "../../bridge/panicWindowBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import type { MessageCatalog } from "../../i18n/types";
import { toast } from "../../shared/ui/overlay/toast";
import { requestConfirm } from "../../shared/ui/overlay/useConfirm";
import { createDeadhandFlow } from "./deadhandFlow";
import { deadhandStore } from "./deadhandStore";
import { createPanicOpener } from "./panicOpener";
import { createPanicRegistrar } from "./panicShortcutRegistrar";
import { panicStore } from "./panicStore";

let copy: MessageCatalog["deadhand"] = enCatalog.deadhand;

/** The wording of the current language, for code that tells the person something without a component. */
export function setDeadhandCopy(next: MessageCatalog["deadhand"]): void {
  copy = next;
}

export function deadhandCopy(): MessageCatalog["deadhand"] {
  return copy;
}

/** Reads the status now: the retry button, and a refusal that said the UI holds stale settings. */
export function refreshDeadhandStatus(): Promise<void> {
  const store = deadhandStore.getState();
  store.markReading();
  return getDeadhandStatus().then(
    (status) => deadhandStore.getState().apply(status),
    () => deadhandStore.getState().markUnreadable(),
  );
}

/** Turning a trigger on, changing it and turning it off, asking through the shared confirm. */
export const deadhandFlow = createDeadhandFlow({
  status: () => deadhandStore.getState().status,
  lockStatus: () => appLockStore.getState().status,
  setPanic: setPanicShortcut,
  setDuress: setDuressPassword,
  setInactivity: setInactivityTimer,
  applyStatus: (status) => deadhandStore.getState().apply(status),
  refreshStatus: () => void refreshDeadhandStatus(),
  refreshLockStatus: refreshAppLockStatus,
  probeShortcut: async (accelerator) => {
    try {
      await registerPanicShortcut(accelerator, () => undefined);
    } catch {
      return false;
    }
    await unregisterPanicShortcut(accelerator).catch(() => undefined);
    return true;
  },
  voiceAccelerator: () => {
    const preference = readScopedVoiceShortcutPreference();
    return preference.global ? scopedVoiceAccelerator(preference.binding) : null;
  },
  confirm: requestConfirm,
  text: deadhandCopy,
  lockText: lockCopy,
  now: () => Date.now(),
});

/** Whether a press of the panic shortcut may open the prompt: the trigger is on, under a password. */
function panicArmed(): boolean {
  const status = deadhandStore.getState().status;
  return status !== null && status.available && status.panicShortcut !== null;
}

/** Bringing the window back and opening the panic prompt; the prompt's end sends the window back. */
export const panicOpener = createPanicOpener({
  store: panicStore,
  armed: panicArmed,
  summon: summonWindow,
  hide: hideWindowToTray,
});

/**
 * The trigger went off under an open prompt (another window turned it off, or the app password that
 * guards it was removed): nothing is asked any more, the window goes back where it was, and the
 * person is told nothing was wiped.
 */
function endPromptWhenDisarmed(): void {
  if (!panicStore.getState().open || panicArmed()) return;
  panicOpener.close();
  toast.show({ tone: "info", title: deadhandCopy().panic.turnedOff });
}

/** Starts following the backend's deadhand into the store; returns the stop. */
export function startDeadhand(): () => void {
  const stopFollowing = followDeadhand((status) => deadhandStore.getState().apply(status));
  const stopWatching = deadhandStore.subscribe(endPromptWhenDisarmed);
  void refreshDeadhandStatus();
  return () => {
    stopFollowing();
    stopWatching();
  };
}

/** Holds the panic shortcut system-wide, whichever the status names. */
export const panicRegistrar = createPanicRegistrar({
  register: registerPanicShortcut,
  unregister: unregisterPanicShortcut,
  onPressed: () => void panicOpener.request(),
  report: (state) => deadhandStore.getState().setShortcut(state),
});

/**
 * The panic prompt's entry: the unlock prompt's rules (one entry at a time, a refusal kept with its
 * wait, nothing sent while a wait runs), with the panic wipe as the command. The right password never
 * answers -- the window hides and the app restarts.
 */
export const panicEntry = createUnlockController({
  unlock: (password) => panicWipe(password),
  now: () => Date.now(),
  applyStatus: () => undefined,
  refreshStatus: () => {
    refreshAppLockStatus();
    void refreshDeadhandStatus();
  },
  stillLocked: () => panicStore.getState().open,
});
