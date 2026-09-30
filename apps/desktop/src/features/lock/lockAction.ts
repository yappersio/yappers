// Locking the app by hand, by Ctrl+L, by the lock button or by the idle timer (test round 1, T30):
// one action, so a double press or a press racing the idle timer asks the backend once. Without an
// app password there is nothing to lock and the action does nothing, so the app works as it always
// did. The lock itself reaches the screen through the status the backend answers and announces.

import { appLockRefusal, type AppLockStatus } from "../../bridge/appLockBridge";
import { lockRefusalKind } from "./lockModel";

export type LockOutcome =
  /** The backend locked the app. */
  | "locked"
  /** It was locked already. */
  | "already"
  /** No password is set (or the lock is not known yet): nothing to lock. */
  | "unavailable"
  /** The backend refused; a notice says so. */
  | "failed";

export interface LockActionDeps {
  status(): AppLockStatus | null;
  lock(): Promise<AppLockStatus>;
  applyStatus(status: AppLockStatus): void;
  /** Reads the status again (a refusal said the app's lock state is not what the UI holds). */
  refreshStatus(): void;
  /** Tells the person the lock could not be done (a toast). */
  notifyFailure(): void;
}

export function createLockAction(deps: LockActionDeps): () => Promise<LockOutcome> {
  let running: Promise<LockOutcome> | null = null;

  async function run(): Promise<LockOutcome> {
    try {
      deps.applyStatus(await deps.lock());
      return "locked";
    } catch (error) {
      if (lockRefusalKind(appLockRefusal(error).code) === "not_set") {
        // The password went away meanwhile; the UI reads it back.
        deps.refreshStatus();
        return "unavailable";
      }
      deps.notifyFailure();
      return "failed";
    }
  }

  return () => {
    if (running !== null) return running;
    const status = deps.status();
    if (status === null || !status.passwordSet) return Promise.resolve("unavailable");
    if (status.locked) return Promise.resolve("already");
    const pending = run().finally(() => {
      running = null;
    });
    running = pending;
    return pending;
  };
}
