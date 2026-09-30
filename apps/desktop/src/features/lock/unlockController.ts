// The password prompt of the lock screen and the startup prompt (test round 1, T30), as a small
// state machine the view renders: one entry at a time, a refused entry kept with its wait, and
// nothing sent while a wait runs or the password could not be one. The backend checks the
// password and owns the backoff (`retryAtMs` in the status and in each refusal); this only
// remembers the last refusal so the screen can name it and count the wait down.
//
// Everything it touches comes in through `UnlockDeps`, so the tests run it on fakes.

import {
  appLockRefusal,
  type AppLockRefusal,
  type AppLockStatus,
} from "../../bridge/appLockBridge";
import {
  backoffRemainingMs,
  latestRetryAt,
  lockRefusalKind,
  passwordProblem,
  refusalNeedsFreshStatus,
} from "./lockModel";

export interface UnlockState {
  /** An entry is out; a second one waits for it. */
  pending: boolean;
  /** The last refused entry (or a password that could not be sent), until the next one starts. */
  problem: AppLockRefusal | null;
}

export type UnlockOutcome =
  /** The backend unlocked the app. */
  | "unlocked"
  /** The backend refused the entry; `problem` says how. */
  | "refused"
  /** The password could not be one (empty, too long): nothing was sent. */
  | "invalid"
  /** A wait is still running: nothing was sent. */
  | "waiting"
  /** An entry is already out: this one was ignored. */
  | "busy";

export interface UnlockDeps {
  unlock(password: string): Promise<AppLockStatus>;
  now(): number;
  applyStatus(status: AppLockStatus): void;
  /** Reads the status again (a refusal said the lock state is not what the screen shows). */
  refreshStatus(): void;
  /** Whether the app is still locked; a refusal that arrives after an unlock elsewhere is dropped. */
  stillLocked(): boolean;
}

export interface UnlockController {
  getState(): UnlockState;
  subscribe(listener: () => void): () => void;
  /**
   * Sends `password`, unless an entry is out, a wait runs (`statusRetryAtMs` is the status's own
   * backoff, which outlives a restart) or the password could not be one.
   */
  submit(password: string, statusRetryAtMs: number | null): Promise<UnlockOutcome>;
  /** Forgets the last refusal (the person is typing again). */
  clearProblem(): void;
}

const IDLE: UnlockState = { pending: false, problem: null };

export function createUnlockController(deps: UnlockDeps): UnlockController {
  let state = IDLE;
  const listeners = new Set<() => void>();

  function set(next: UnlockState) {
    state = next;
    for (const listener of [...listeners]) listener();
  }

  return {
    getState: () => state,
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    clearProblem() {
      if (state.problem !== null && !state.pending) set({ ...state, problem: null });
    },
    async submit(password, statusRetryAtMs) {
      if (state.pending) return "busy";
      const invalid = passwordProblem(password);
      if (invalid !== null) {
        set({
          pending: false,
          problem: {
            code: invalid === "empty" ? "app_password_empty" : "app_password_too_long",
            retryAtMs: null,
          },
        });
        return "invalid";
      }
      const until = latestRetryAt(state.problem?.retryAtMs ?? null, statusRetryAtMs);
      if (backoffRemainingMs(until, deps.now()) > 0) return "waiting";
      set({ pending: true, problem: null });
      try {
        deps.applyStatus(await deps.unlock(password));
        set(IDLE);
        return "unlocked";
      } catch (error) {
        const refusal = appLockRefusal(error);
        // An unlock that landed elsewhere meanwhile leaves nothing to refuse.
        set({ pending: false, problem: deps.stillLocked() ? refusal : null });
        if (refusalNeedsFreshStatus(lockRefusalKind(refusal.code))) deps.refreshStatus();
        return "refused";
      }
    },
  };
}
