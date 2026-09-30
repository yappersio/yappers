// The owner of the app lock (test round 1, T30), above the shell gate: it follows the backend's lock,
// and decides what shows.
//
// - Until the first status arrives nothing of the app shows (a cover), and nothing mounts.
// - At a start with a password the shell has not mounted and nothing connects: the startup prompt
//   is the whole window; the unlock starts the network, and the shell mounts after it.
// - A lock while running (the lock button, Ctrl+L, the idle timer) leaves the app mounted -- the
//   network, calls and notifications run on -- hidden behind the lock screen, with every open
//   dialog, menu and the command palette closed.
// - Without a password nothing here changes the app.
//
// The lock screen renders into a root of its own, above every layer root.

import { useEffect, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";

import { useI18n } from "../../i18n/I18nProvider";
import { usePanicOpen } from "../deadhand/panicStore";
import { useAppLockPhase, usePasswordSet } from "./appLockStore";
import { LockScreen } from "./LockScreen";
import { ensureLockRoot } from "./lockDom";
import { setLockCopy } from "./lockCopy";
import { startAppLock, unlockController } from "./lockRuntime";
import {
  useAnswerAfterUnlock,
  useCoverApp,
  useIdleLock,
  useLockShortcut,
} from "./useLockEffects";

function useLockRoot(): HTMLElement | null {
  const [root, setRoot] = useState<HTMLElement | null>(() =>
    typeof document === "undefined" ? null : ensureLockRoot(document),
  );
  useEffect(() => {
    // A hot reload or a gallery that removed the root gets a fresh one.
    if (root === null || !root.isConnected) setRoot(ensureLockRoot(document));
  }, [root]);
  return root;
}

export function AppLockOwner({ children }: { children: ReactNode }) {
  const { messages } = useI18n();
  const phase = useAppLockPhase();
  const passwordSet = usePasswordSet();
  const panicOpen = usePanicOpen();
  const root = useLockRoot();

  useEffect(() => setLockCopy(messages.lock), [messages]);
  useEffect(() => startAppLock(), []);
  // A refusal of the last lock does not wait for the next one: an unlock from anywhere ends it.
  useEffect(() => {
    if (phase === "open") unlockController.clearProblem();
  }, [phase]);
  useLockShortcut();
  useIdleLock(phase === "open" && passwordSet);
  // The panic prompt (test round 1, T44) covers an open app the way the lock does.
  useCoverApp(phase !== "open" || panicOpen);
  useAnswerAfterUnlock(phase);

  return (
    <>
      {(phase === "open" || phase === "locked") && children}
      {root !== null && createPortal(<LockScreen phase={phase} />, root)}
    </>
  );
}
