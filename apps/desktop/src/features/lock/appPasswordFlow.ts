// Setting, changing and removing the app password from Settings (test round 1, T30). One command at
// a time; each flow checks what it can before it asks the backend (an empty or over-long password,
// two entries that differ, the state it needs) and checks the state again when it acts, because the
// lock can arrive between the click and the command: a password set, changed or removed needs the
// app unlocked and, for change and removal, the current password. Removing asks first through the
// shared confirm, and the confirm re-checks the state when it is accepted. When deadhand triggers are
// on (test round 1, T44) the question names them: they need the password and go with it.
//
// Everything it touches comes in through `AppPasswordFlowDeps`, so the tests run it on fakes.

import {
  appLockRefusal,
  type AppLockRefusal,
  type AppLockStatus,
} from "../../bridge/appLockBridge";
import type { MessageCatalog } from "../../i18n/types";
import type { ConfirmRequest, ConfirmResult } from "../../shared/ui/overlay/confirmQueue";
import type { DeadhandTrigger } from "../deadhand/deadhandModel";
import {
  backoffRemainingMs,
  lockRefusalKind,
  passwordProblem,
  refusalNeedsFreshStatus,
  refusalText,
} from "./lockModel";

/** What a form checks before it asks the backend; each has its own line of words. */
export type PasswordFormProblem =
  | "empty"
  | "too_long"
  | "current_required"
  | "mismatch"
  | "same"
  /** The app's lock state is not what the form needs (already set, not set, or locked meanwhile). */
  | "stale";

export type FlowResult =
  /** The backend did it. */
  | { kind: "done" }
  /** The form's own check failed; nothing was sent. */
  | { kind: "invalid"; problem: PasswordFormProblem }
  /** The backend refused. */
  | { kind: "refused"; refusal: AppLockRefusal }
  /** The question was declined. */
  | { kind: "cancelled" }
  /** Another command is running: this one was ignored. */
  | { kind: "busy" };

export interface AppPasswordFlowDeps {
  status(): AppLockStatus | null;
  set(current: string | null, next: string): Promise<AppLockStatus>;
  remove(current: string): Promise<AppLockStatus>;
  applyStatus(status: AppLockStatus): void;
  refreshStatus(): void;
  confirm<R>(request: ConfirmRequest<R>): Promise<ConfirmResult<R>>;
  text(): MessageCatalog["lock"];
  now(): number;
  /** The deadhand triggers that are on (test round 1, T44): removing the password turns them off. */
  armedTriggers(): readonly DeadhandTrigger[];
  /** #173: the line to add when removing the password unlocks this device's locked chats. */
  chatLockWarning?(): string | null;
}

export interface AppPasswordFlow {
  setPassword(input: { next: string; repeat: string }): Promise<FlowResult>;
  changePassword(input: { current: string; next: string; repeat: string }): Promise<FlowResult>;
  removePassword(input: { current: string }): Promise<FlowResult>;
}

export function createAppPasswordFlow(deps: AppPasswordFlowDeps): AppPasswordFlow {
  let running = false;

  /** The app is unlocked and its password is (or is not) set, as the form needs. */
  function readyFor(passwordSet: boolean): boolean {
    const status = deps.status();
    return status !== null && !status.locked && status.passwordSet === passwordSet;
  }

  /** The password to be set, checked: `null` when it may go to the backend. */
  function checkNew(next: string, repeat: string): PasswordFormProblem | null {
    const problem = passwordProblem(next);
    if (problem !== null) return problem;
    return next === repeat ? null : "mismatch";
  }

  async function command(
    action: () => Promise<AppLockStatus>,
  ): Promise<FlowResult> {
    running = true;
    try {
      deps.applyStatus(await action());
      return { kind: "done" };
    } catch (error) {
      const refusal = appLockRefusal(error);
      if (refusalNeedsFreshStatus(lockRefusalKind(refusal.code))) deps.refreshStatus();
      return { kind: "refused", refusal };
    } finally {
      running = false;
    }
  }

  return {
    async setPassword({ next, repeat }) {
      if (running) return { kind: "busy" };
      const problem = checkNew(next, repeat);
      if (problem !== null) return { kind: "invalid", problem };
      if (!readyFor(false)) return { kind: "invalid", problem: "stale" };
      return command(() => deps.set(null, next));
    },

    async changePassword({ current, next, repeat }) {
      if (running) return { kind: "busy" };
      if (passwordProblem(current) === "empty") {
        return { kind: "invalid", problem: "current_required" };
      }
      const problem = passwordProblem(current) ?? checkNew(next, repeat);
      if (problem !== null) return { kind: "invalid", problem };
      if (next === current) return { kind: "invalid", problem: "same" };
      if (!readyFor(true)) return { kind: "invalid", problem: "stale" };
      return command(() => deps.set(current, next));
    },

    async removePassword({ current }) {
      if (running) return { kind: "busy" };
      const problem = passwordProblem(current);
      if (problem !== null) {
        return { kind: "invalid", problem: problem === "empty" ? "current_required" : problem };
      }
      if (!readyFor(true)) return { kind: "invalid", problem: "stale" };
      running = true;
      try {
        return await askAndRemove(current);
      } finally {
        running = false;
      }
    },
  };

  async function askAndRemove(current: string): Promise<FlowResult> {
    const text = deps.text();
    const changed = text.settings.removeChanged;
    const armed = deps.armedTriggers();
    const chatLock = deps.chatLockWarning?.() ?? null;
    const details = [
      armed.length === 0 ? null : text.settings.removeConfirmDeadhand(armed),
      chatLock,
    ].filter((line): line is string => line !== null);
    // What the backend refused with, if it did: the dialog shows it and stays open.
    const outcome: { refusal: AppLockRefusal | null } = { refusal: null };
    const answer = await deps.confirm<null>({
      title: text.settings.removeConfirmTitle,
      description: text.settings.removeConfirmDescription,
      confirmLabel: text.settings.removeConfirmAction,
      // The triggers that need the password go with it, and the question says which; so does a
      // chat lock the removal would open.
      details: details.length === 0 ? undefined : details.join(" "),
      tone: "danger",
      target: {
        key: "app-password-remove",
        isCurrent: () => readyFor(true),
        invalidatedMessage: changed,
      },
      // The state is read again when the question is accepted: the lock or another window may
      // have changed it while the person decided.
      action: async () => {
        if (!readyFor(true)) return { ok: false, message: changed };
        try {
          deps.applyStatus(await deps.remove(current));
          return { ok: true, value: null };
        } catch (error) {
          const refusal = appLockRefusal(error);
          outcome.refusal = refusal;
          if (refusalNeedsFreshStatus(lockRefusalKind(refusal.code))) deps.refreshStatus();
          const remaining = backoffRemainingMs(refusal.retryAtMs, deps.now());
          return { ok: false, message: refusalText(deps.text(), refusal, remaining) };
        }
      },
    });
    if (answer.status === "confirmed") return { kind: "done" };
    if (answer.status === "invalidated") return { kind: "invalid", problem: "stale" };
    // A refusal keeps the dialog open; leaving it afterwards is a cancel that still names the refusal.
    return outcome.refusal === null
      ? { kind: "cancelled" }
      : { kind: "refused", refusal: outcome.refusal };
  }
}
