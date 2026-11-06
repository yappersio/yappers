// Locking the app by hand, by Ctrl+L, by the lock button or by the idle timer (test round 1, T30):
// one action, so a double press or a press racing the idle timer asks the backend once. Without an
// app password there is nothing to lock and the action does nothing, so the app works as it always
// did. The lock itself reaches the screen through the status the backend answers and announces.

import { appLockRefusal, type AppLockStatus } from "../../bridge/appLockBridge";
import type { ConfirmRequest, ConfirmResult } from "../../shared/ui/overlay/confirmQueue";
import type { LiveOnDevice } from "./lockedCalls";
import { lockRefusalKind } from "./lockModel";

export type LockOutcome =
  /** The backend locked the app. */
  | "locked"
  /** It was locked already. */
  | "already"
  /** No password is set (or the lock is not known yet): nothing to lock. */
  | "unavailable"
  /** The backend refused; a notice says so. */
  | "failed"
  /** The person kept the stream: asked first (issue #133), they chose Cancel. */
  | "kept";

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

export interface LockByHandDeps {
  /** The lock itself (`createLockAction`). */
  lock(): Promise<LockOutcome>;
  status(): AppLockStatus | null;
  /** Whether this device is in a call or sends its screen or camera now. */
  live(): LiveOnDevice;
  confirm(request: ConfirmRequest<null>): Promise<ConfirmResult<null>>;
  /** The confirm's words for this live state. */
  question(live: LiveOnDevice & { stream: "screen" | "camera" }): ConfirmRequest<null>;
  /** Ends this device's stream the way its Stop button does, so viewers see a normal end. */
  endStream(): Promise<void>;
}

/**
 * The lock by hand (the lock button, Ctrl+L, Settings' Lock now; issue #133). A lock ends this
 * device's stream (screen, Go Live or camera), so while one runs the person is asked first; only
 * on Lock is the stream ended, cleanly, and then the app locked. A call keeps running behind the
 * lock screen (its chip has Mute and Hang up), so a call alone asks nothing. A press while the
 * question is open is the same question.
 */
export function createLockByHand(deps: LockByHandDeps): () => Promise<LockOutcome> {
  let asking: Promise<LockOutcome> | null = null;

  async function ask(stream: "screen" | "camera", inCall: boolean): Promise<LockOutcome> {
    const answer = await deps.confirm(deps.question({ inCall, stream }));
    if (answer.status !== "confirmed") return "kept";
    await deps.endStream().catch(() => undefined);
    return deps.lock();
  }

  return () => {
    if (asking !== null) return asking;
    const status = deps.status();
    const live = deps.live();
    if (status === null || !status.passwordSet || status.locked || live.stream === null) {
      return deps.lock();
    }
    const pending = ask(live.stream, live.inCall).finally(() => {
      asking = null;
    });
    asking = pending;
    return pending;
  };
}
