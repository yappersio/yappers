import type { ContactSnapshot } from "../../bridge/backend";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import type {
  AppOpenIntent,
  OpenIntentRejection,
} from "./types";

export type OpenIntentGate =
  | { mode: "launching" }
  | { mode: "uninitialized" | "backup-pending" | "recovery" }
  | {
      mode: "ready";
      accountId: string;
      contacts: readonly ContactSnapshot[];
    };

export interface OpenIntentHandlers {
  onIntent(intent: AppOpenIntent): void;
  onRejected(reason: OpenIntentRejection): void;
  onClearEphemeral(): void;
}

export type OpenIntentAcceptResult =
  | "queued"
  | "dispatched"
  | "duplicate"
  | "rejected";

const MAX_PENDING = 8;
const MAX_SEEN = 32;
const DEDUPE_WINDOW_MS = 2_000;

export class OpenIntentCoordinator {
  private gate: OpenIntentGate = { mode: "launching" };
  private handlers: OpenIntentHandlers | null = null;
  private pending: AppOpenIntent[] = [];
  private readonly seen = new Map<string, number>();
  private activeAccountId: string | null = null;

  constructor(private readonly mobile = isMobileRuntime()) {}

  setGate(gate: OpenIntentGate): void {
    const nextAccountId = gate.mode === "ready" ? gate.accountId : null;
    if (
      this.activeAccountId !== null &&
      nextAccountId !== this.activeAccountId &&
      (!this.mobile || gate.mode !== "launching")
    ) {
      this.clearPending();
      this.handlers?.onClearEphemeral();
      if (this.mobile) this.activeAccountId = null;
    }
    if (nextAccountId !== null) this.activeAccountId = nextAccountId;
    this.gate = gate;
    if (
      gate.mode === "uninitialized" ||
      gate.mode === "backup-pending" ||
      gate.mode === "recovery"
    ) {
      const retained = this.pending.filter(waitsForAccount);
      if (retained.length !== this.pending.length) {
        this.pending = retained;
        this.handlers?.onRejected("account-not-ready");
      }
      this.handlers?.onClearEphemeral();
      return;
    }
    this.drain();
  }

  registerHandlers(handlers: OpenIntentHandlers): () => void {
    this.handlers = handlers;
    this.drain();
    return () => {
      if (this.handlers === handlers) this.handlers = null;
    };
  }

  accept(
    intent: AppOpenIntent,
    nowMs = Date.now(),
  ): OpenIntentAcceptResult {
    this.pruneSeen(nowMs);
    const key = intentKey(intent);
    if (this.seen.has(key)) return "duplicate";
    this.seen.set(key, nowMs);
    this.boundSeen();

    if (
      (this.gate.mode === "uninitialized" ||
        this.gate.mode === "backup-pending" ||
        this.gate.mode === "recovery") &&
      !waitsForAccount(intent)
    ) {
      this.handlers?.onRejected("account-not-ready");
      return "rejected";
    }
    if (
      this.gate.mode === "ready" &&
      this.handlers !== null &&
      !intentAllowed(intent, this.gate.contacts)
    ) {
      this.handlers.onRejected("target-unavailable");
      return "rejected";
    }
    if (this.pending.length === MAX_PENDING) {
      this.pending.shift();
      this.handlers?.onRejected("queue-overflow");
    }
    this.pending.push(intent);
    const before = this.pending.length;
    this.drain();
    return this.pending.length < before ? "dispatched" : "queued";
  }

  reject(reason: OpenIntentRejection): void {
    this.handlers?.onRejected(reason);
  }

  pendingCount(): number {
    return this.pending.length;
  }

  reset(): void {
    this.clearPending();
    this.gate = { mode: "launching" };
    this.activeAccountId = null;
    this.handlers = null;
  }

  private drain(): void {
    if (this.gate.mode !== "ready" || this.handlers === null) return;
    while (this.pending.length > 0) {
      const intent = this.pending.shift()!;
      if (!intentAllowed(intent, this.gate.contacts)) {
        this.handlers.onRejected("target-unavailable");
        continue;
      }
      this.handlers.onIntent(intent);
    }
  }

  private clearPending(): void {
    this.pending = [];
    this.seen.clear();
  }

  private pruneSeen(nowMs: number): void {
    for (const [key, seenAt] of this.seen) {
      if (seenAt > nowMs || nowMs - seenAt > DEDUPE_WINDOW_MS) {
        this.seen.delete(key);
      }
    }
  }

  private boundSeen(): void {
    while (this.seen.size > MAX_SEEN) {
      this.seen.delete(this.seen.keys().next().value!);
    }
  }
}

/**
 * An invite or friend link is often what brings a person here, so it waits for the account they
 * are making (or restoring) and opens once it is ready. It never opens before that.
 */
function waitsForAccount(intent: AppOpenIntent): boolean {
  return intent.kind === "join-space" || intent.kind === "add-friend";
}

function intentAllowed(
  intent: AppOpenIntent,
  contacts: readonly ContactSnapshot[],
): boolean {
  if (intent.kind !== "open-person" && intent.kind !== "open-message") {
    return true;
  }
  return contacts.some(
    (contact) =>
      contact.accountId === intent.accountId &&
      contact.state === "accepted",
  );
}

function intentKey(intent: AppOpenIntent): string {
  switch (intent.kind) {
    case "navigate":
      return `navigate:${intent.route.kind}`;
    case "add-friend":
      return `add-friend:${intent.invite}`;
    case "open-person":
    case "open-message":
      return `${intent.kind}:${intent.accountId}`;
    case "join-space":
      return `join-space:${intent.link}`;
    case "add-yapp":
      return `add-yapp:${intent.src}`;
  }
}

export const openIntentCoordinator = new OpenIntentCoordinator();
