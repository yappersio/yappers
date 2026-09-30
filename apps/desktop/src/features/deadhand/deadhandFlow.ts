// Turning a deadhand trigger on, changing it and turning it off from Settings (test round 1, T44).
// One command at a time; the flow checks what it can before it asks the backend (the password, the
// duress password twice, the shortcut, the recovery words), and checks the state again when it acts,
// because the lock or another window can change it between the click and the command: a trigger
// changes only while the app is unlocked with an app password, turning one on needs the recovery
// proof, and the backend refuses a wrong password with a wait. Turning on and off ask first through
// the shared confirm, in plain words about what a wipe loses, and the confirm re-checks the state when
// it is accepted; a refusal shows in the open confirm, and leaving it afterwards is a cancel that still
// names the refusal.
//
// Everything it touches comes in through `DeadhandFlowDeps`, so the tests run it on fakes.

import {
  appLockRefusal,
  type AppLockRefusal,
  type AppLockStatus,
} from "../../bridge/appLockBridge";
import {
  isPanicShortcut,
  type DeadhandInactivityDays,
  type DeadhandRecoveryProof,
  type DeadhandStatus,
} from "../../bridge/deadhandBridge";
import type { MessageCatalog } from "../../i18n/types";
import type { ConfirmRequest, ConfirmResult } from "../../shared/ui/overlay/confirmQueue";
import { lockRefusalKind, passwordProblem, refusalNeedsFreshStatus } from "../lock/lockModel";
import {
  buildProof,
  isTriggerOn,
  refusalLine,
  type DeadhandMode,
  type DeadhandProblem,
  type DeadhandTrigger,
  type ProofInput,
} from "./deadhandModel";

/** What a form asks of one trigger; `null` turns it off. */
export type DeadhandRequest =
  | { trigger: "panic"; shortcut: string | null }
  | { trigger: "duress"; duress: string | null; repeat: string }
  | { trigger: "inactivity"; days: DeadhandInactivityDays | null };

export interface DeadhandSubmission {
  request: DeadhandRequest;
  /** The app password, which every change asks for. */
  password: string;
  /** What turning a trigger on needs: the words for the positions asked, or another device. */
  proof: ProofInput | null;
}

export type DeadhandFlowResult =
  /** The backend did it; `mode` is what it was. */
  | { kind: "done"; mode: DeadhandMode }
  /** The form's own check failed; nothing was sent. */
  | { kind: "invalid"; problem: DeadhandProblem }
  /** The backend refused. */
  | { kind: "refused"; refusal: AppLockRefusal }
  /** The question was declined. */
  | { kind: "cancelled" }
  /** Another change is running: this one was ignored. */
  | { kind: "busy" };

export interface DeadhandFlowDeps {
  status(): DeadhandStatus | null;
  lockStatus(): AppLockStatus | null;
  setPanic(
    password: string,
    shortcut: string | null,
    proof: DeadhandRecoveryProof | null,
  ): Promise<DeadhandStatus>;
  setDuress(
    password: string,
    duress: string | null,
    proof: DeadhandRecoveryProof | null,
  ): Promise<DeadhandStatus>;
  setInactivity(
    password: string,
    days: DeadhandInactivityDays | null,
    proof: DeadhandRecoveryProof | null,
  ): Promise<DeadhandStatus>;
  applyStatus(status: DeadhandStatus): void;
  /** Reads the deadhand status again (a refusal said the settings are not what the UI holds). */
  refreshStatus(): void;
  /** Reads the app lock status again (a refusal said the lock is not what the UI holds). */
  refreshLockStatus(): void;
  /** Whether Hub can take `accelerator` from the system: it is registered and let go again. */
  probeShortcut(accelerator: string): Promise<boolean>;
  /** The key combination push-to-talk holds system-wide, if it does. */
  voiceAccelerator(): string | null;
  confirm<R>(request: ConfirmRequest<R>): Promise<ConfirmResult<R>>;
  text(): MessageCatalog["deadhand"];
  lockText(): MessageCatalog["lock"];
  now(): number;
}

export interface DeadhandFlow {
  submit(submission: DeadhandSubmission): Promise<DeadhandFlowResult>;
}

/** What `request` does to its trigger in `status`: on (it was off), change, or off. */
export function requestMode(status: DeadhandStatus, request: DeadhandRequest): DeadhandMode {
  const off =
    (request.trigger === "panic" && request.shortcut === null) ||
    (request.trigger === "duress" && request.duress === null) ||
    (request.trigger === "inactivity" && request.days === null);
  if (off) return "off";
  return isTriggerOn(status, request.trigger) ? "change" : "on";
}

function invalid(problem: DeadhandProblem): DeadhandFlowResult {
  return { kind: "invalid", problem };
}

export function createDeadhandFlow(deps: DeadhandFlowDeps): DeadhandFlow {
  let running = false;

  /** The state the change needs: an app password, the app unlocked, the trigger as the mode expects. */
  function fits(trigger: DeadhandTrigger, mode: DeadhandMode): boolean {
    const status = deps.status();
    const lock = deps.lockStatus();
    if (status === null || !status.available || lock === null || lock.locked) return false;
    return mode === "on" ? !isTriggerOn(status, trigger) : isTriggerOn(status, trigger);
  }

  /** A problem with what the form holds of the request itself, else `null`. */
  function requestProblem(
    status: DeadhandStatus,
    request: DeadhandRequest,
    mode: DeadhandMode,
  ): DeadhandProblem | null {
    if (mode === "off") return null;
    switch (request.trigger) {
      case "panic": {
        const shortcut = request.shortcut ?? "";
        if (!isPanicShortcut(shortcut)) return "shortcut_missing";
        if (shortcut === status.panicShortcut) return "shortcut_unchanged";
        if (shortcut === deps.voiceAccelerator()) return "shortcut_voice";
        return null;
      }
      case "duress": {
        const duress = request.duress ?? "";
        const problem = passwordProblem(duress);
        if (problem !== null) return problem === "empty" ? "duress_empty" : "duress_too_long";
        return duress === request.repeat ? null : "duress_mismatch";
      }
      case "inactivity":
        return request.days === status.inactivityDays ? "period_unchanged" : null;
    }
  }

  function command(
    request: DeadhandRequest,
    password: string,
    proof: DeadhandRecoveryProof | null,
  ): Promise<DeadhandStatus> {
    switch (request.trigger) {
      case "panic":
        return deps.setPanic(password, request.shortcut, proof);
      case "duress":
        return deps.setDuress(password, request.duress, proof);
      case "inactivity":
        return deps.setInactivity(password, request.days, proof);
    }
  }

  /** Runs the change; a refusal is returned (and the UI's copy of what it refused about refreshed). */
  async function run(
    request: DeadhandRequest,
    password: string,
    proof: DeadhandRecoveryProof | null,
  ): Promise<AppLockRefusal | null> {
    try {
      deps.applyStatus(await command(request, password, proof));
      return null;
    } catch (error) {
      const refusal = appLockRefusal(error);
      if (refusalNeedsFreshStatus(lockRefusalKind(refusal.code))) {
        deps.refreshLockStatus();
        deps.refreshStatus();
      }
      return refusal;
    }
  }

  async function ask(
    submission: DeadhandSubmission,
    mode: "on" | "off",
    proof: DeadhandRecoveryProof | null,
  ): Promise<DeadhandFlowResult> {
    const { request, password } = submission;
    const text = deps.text();
    // What the backend refused with, if it did: the dialog shows it and stays open.
    const outcome: { refusal: AppLockRefusal | null } = { refusal: null };
    const answer = await deps.confirm<null>({
      title: text.confirm.title(request.trigger, mode),
      description: text.confirm.description(request.trigger, mode),
      confirmLabel: text.confirm.action(mode),
      tone: mode === "on" ? "danger" : "neutral",
      target: {
        key: `deadhand-${request.trigger}`,
        isCurrent: () => fits(request.trigger, mode),
        invalidatedMessage: text.confirm.changed,
      },
      // The state is read again when the question is accepted: the lock or another window may have
      // changed it while the person decided.
      action: async () => {
        if (!fits(request.trigger, mode)) return { ok: false, message: text.confirm.changed };
        const refusal = await run(request, password, proof);
        if (refusal === null) return { ok: true, value: null };
        outcome.refusal = refusal;
        return { ok: false, message: refusalLine(text, deps.lockText(), refusal, deps.now()) };
      },
    });
    if (answer.status === "confirmed") return { kind: "done", mode };
    if (answer.status === "invalidated") return invalid("stale");
    return outcome.refusal === null
      ? { kind: "cancelled" }
      : { kind: "refused", refusal: outcome.refusal };
  }

  async function submitOnce(submission: DeadhandSubmission): Promise<DeadhandFlowResult> {
    const { request, password } = submission;
    const status = deps.status();
    const lock = deps.lockStatus();
    if (lock !== null && lock.locked) return invalid("locked");
    if (status === null || !status.available || lock === null) return invalid("stale");
    const mode = requestMode(status, request);
    // A trigger already off has nothing to turn off; one already on has nothing to turn on.
    if (mode === "off" && !isTriggerOn(status, request.trigger)) return invalid("stale");
    const passwordIssue = passwordProblem(password);
    if (passwordIssue !== null) {
      return invalid(passwordIssue === "empty" ? "password_empty" : "password_too_long");
    }
    const problem = requestProblem(status, request, mode);
    if (problem !== null) return invalid(problem);
    let proof: DeadhandRecoveryProof | null = null;
    if (mode === "on") {
      proof = submission.proof === null ? null : buildProof(submission.proof);
      if (proof === null) return invalid("proof_incomplete");
    }
    // A shortcut Hub cannot take would leave the trigger on and dead: refuse before anything changes.
    if (request.trigger === "panic" && request.shortcut !== null) {
      if (!(await deps.probeShortcut(request.shortcut))) return invalid("shortcut_unavailable");
      if (!fits(request.trigger, mode)) return invalid("stale");
    }
    if (mode === "change") {
      const refusal = await run(request, password, null);
      return refusal === null ? { kind: "done", mode } : { kind: "refused", refusal };
    }
    return ask(submission, mode, proof);
  }

  return {
    async submit(submission) {
      if (running) return { kind: "busy" };
      running = true;
      try {
        return await submitOnce(submission);
      } finally {
        running = false;
      }
    },
  };
}
