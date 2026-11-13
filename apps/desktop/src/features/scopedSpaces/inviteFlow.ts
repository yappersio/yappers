// The invite flow's session (test round 1, wave 3, T41; a friend's own Invite in the #74
// follow-up): what became of each person's invite. One friend can be invited from their row without
// leaving the picker, or every ticked friend in one run that morphs into the sending view and
// returns with a summary. Either way each person gets their own one-person invite as a direct
// message. This module is pure of React, the bridge and the stores: it takes its senders, its clock
// and its delivery evidence as `InviteFlowDeps`, so the states can be driven and tested one by one.
//
// What a person's row may claim (never more than the app can prove):
// - `sending`: the invite is being made, or the message is being handed to the outbox.
// - `queued`: the message is in this device's durable outbox (`send_packet` always answers
//   "deferred"): it goes out, through a mailbox when the person is offline, and reaches them when
//   they come online. Nothing more is claimed.
// - `delivered`: a device of theirs confirmed the message. Only the response's own verified receipt
//   or the outbox's "received" activity says so; the activity's "sent" is not receipt evidence.
// - `failed`: no invite was made, the message was refused, or the outbox gave up on it.
// The flow lives in its own store, not in the dialog: closing the dialog while a multi-person run
// is going leaves it running, and a summary toast tells how it ended; a row's own send finishes
// too. What each invite's message did (`delivery`, by the invite's operation id) is kept in memory
// for the session, so "Invites you sent" can say it; issuing an invite proves nothing about its
// message, and nothing survives a restart.

import { createStore, type StoreApi } from "zustand/vanilla";

import type { ActivityItemSnapshot, AppSnapshot, PacketDeliveryResponse } from "../../bridge/backend";
import { commandErrorCode } from "../../bridge/scopedValidation";

import type { InviteEligibility, InvitePerson } from "./inviteCandidates";

/** How long the sending view stays after the last person settles cleanly, so its ending is seen. */
export const RETURN_HOLD_MS = 1400;
/** An invite lives thirty days (`ROOM_TARGET_INVITE_DEFAULT_LIFETIME_MS`). */
export const INVITE_LIFETIME_MS = 30 * 24 * 60 * 60 * 1000;
/** A send reuses the invite already made for a person only while it has at least a day left. */
export const INVITE_REUSE_MS = INVITE_LIFETIME_MS - 24 * 60 * 60 * 1000;
/** How many people are handled at once: the backend signs one invite at a time anyway. */
const CONCURRENT_INVITES = 4;
/** Invites whose message this session remembers, newest kept. */
const MAX_DELIVERY_EVIDENCE = 256;

/** The failure codes this flow makes itself, beside the backend's. */
export const INVITE_SKIPPED_CODES = {
  member: "invite_already_member",
  blocked: "invite_blocked",
  not_friend: "invite_not_friend",
} as const;

/** The code of a send whose invite was revoked before its message went out. */
export const INVITE_REVOKED_CODE = "invite_revoked";

export type InviteStatus =
  | { kind: "sending" }
  | { kind: "delivered" }
  | { kind: "queued" }
  | { kind: "failed"; errorCode: string; retryable: boolean };

export interface InviteRow {
  person: InvitePerson;
  status: InviteStatus;
  /** The signed invite the message carries, once it was made. */
  inviteOperationId: string | null;
  /** The direct message's delivery, once the outbox took it. */
  deliveryId: string | null;
  /** Counts the row's sends; the continuation of an earlier one is ignored. */
  attempt: number;
}

/** Someone chosen who could not be invited when Invite was pressed, and why. */
export interface SkippedInvite {
  person: InvitePerson;
  reason: Exclude<InviteEligibility, "ok">;
}

export interface InviteFlowState {
  /** `sending` is the morphed view; `compose` is the picker (and the summary once a run ended). */
  phase: "compose" | "sending";
  chosen: readonly InvitePerson[];
  /**
   * The people this visit is inviting: one row per press of a friend's own Invite, or the rows of
   * a multi-person run while the sending view is up. A row in `compose` keeps its spinner and its
   * outcome beside that friend.
   */
  rows: readonly InviteRow[];
  skipped: readonly SkippedInvite[];
  /** The last run ended and the picker shows its summary; the next edit clears it. */
  finished: boolean;
  /** The run ended while the dialog was closed: the next opening keeps its people and summary. */
  carried: boolean;
  /** This session's own evidence of each invite's message, by the invite's operation id. */
  delivery: Readonly<Record<string, InviteDelivery>>;
}

/** What this session saw become of the message that carried one invite. */
export interface InviteDelivery {
  status: InviteStatus["kind"];
  deliveryId: string | null;
}

export interface InviteSummary {
  total: number;
  delivered: number;
  queued: number;
  failed: number;
  skipped: number;
}

export type CreateInviteResult =
  | { ok: true; linkText: string; inviteOperationId: string }
  | { ok: false; errorCode: string };

export interface InviteFlowDeps {
  /** The account on screen: the delivery watchers are keyed by it. */
  localAccountId: string;
  /** Makes a one-person invite of the Space for `accountId`. */
  createInvite(accountId: string): Promise<CreateInviteResult>;
  /** Sends `text` to a friend as a direct message; rejects with a backend error. */
  sendMessage(accountId: string, text: string): Promise<PacketDeliveryResponse>;
  /** The outbox's recent activity, the evidence of delivery. */
  readActivity(): Promise<readonly ActivityItemSnapshot[]>;
  /** Hears every change to a conversation's deliveries; returns the release. */
  watchDeliveries(localAccountId: string, peerAccountId: string, onChange: () => void): () => void;
  /** Whether `accountId` can be invited now, read from the live contacts and members. */
  eligibility(accountId: string): InviteEligibility;
  adoptSnapshot(snapshot: AppSnapshot): void;
  now(): number;
  /** A run ended while the dialog was closed. */
  notify(summary: InviteSummary): void;
  /** A single row's send failed while the dialog was closed. */
  notifyPersonFailure?(name: string, errorCode: string): void;
}

export interface InviteFlow {
  readonly store: StoreApi<InviteFlowState>;
  choose(person: InvitePerson): void;
  unchoose(accountId: string): void;
  /**
   * Invites the chosen people. `busy` while a run is on (a double press); `nothing` when no one is
   * chosen, or no one chosen can be invited any more (the skipped ones are then in the state).
   */
  start(): "started" | "busy" | "nothing";
  /**
   * Invites one friend from the picker without leaving it: their row gets a spinner, then its
   * outcome. `busy` while that friend is already being invited or has an invite; `nothing` when
   * they can no longer be invited (the row says why).
   */
  invitePerson(person: InvitePerson): "started" | "busy" | "nothing";
  /** Sends a failed person's invite again; `skipped` when they can no longer be invited. */
  retry(accountId: string): "retrying" | "skipped" | "unknown";
  retryAll(): void;
  /** Leaves the sending view for the picker; does nothing while anyone is still being invited. */
  back(): void;
  /** Clears the summary. */
  dismissSummary(): void;
  /**
   * The invite was revoked: it is never sent again from the reuse cache, and an answer still on its
   * way cannot put it back. A send of it that has not reached the outbox fails.
   */
  forgetInvite(inviteOperationId: string): void;
  /**
   * The dialog opened: a picker with nothing from an earlier visit, unless a run ended while the
   * dialog was closed. Returns the call for when it closes.
   */
  attach(): () => void;
  dispose(): void;
}

export const IDLE_INVITE_FLOW_STATE: InviteFlowState = {
  phase: "compose",
  chosen: [],
  rows: [],
  skipped: [],
  finished: false,
  carried: false,
  delivery: {},
};

/** `delivery` with `inviteOperationId`'s evidence set, the oldest dropped past the bound (pure). */
export function recordDelivery(
  delivery: Readonly<Record<string, InviteDelivery>>,
  inviteOperationId: string,
  evidence: InviteDelivery,
): Readonly<Record<string, InviteDelivery>> {
  const kept = Object.entries(delivery).filter(([id]) => id !== inviteOperationId);
  const room = kept.slice(Math.max(0, kept.length - (MAX_DELIVERY_EVIDENCE - 1)));
  return { ...Object.fromEntries(room), [inviteOperationId]: evidence };
}

/** What the run did, counted (pure). */
export function summarizeInvites(
  rows: readonly InviteRow[],
  skipped: readonly SkippedInvite[],
): InviteSummary {
  const count = (kind: InviteStatus["kind"]) => rows.filter((row) => row.status.kind === kind).length;
  return {
    total: rows.length,
    delivered: count("delivered"),
    queued: count("queued"),
    failed: count("failed"),
    skipped: skipped.length,
  };
}

/**
 * What the outbox's activity says about a queued invite (pure): a receipt is delivery; a delivery
 * the outbox ended is a failure (a person who ignores or blocks the sender cannot be retried);
 * anything else changes nothing.
 */
export function inviteStatusFromActivity(item: ActivityItemSnapshot): InviteStatus | null {
  switch (item.state) {
    case "received":
      return { kind: "delivered" };
    case "failed":
    case "expired":
    case "unavailable":
      return { kind: "failed", errorCode: `delivery_${item.state}`, retryable: true };
    case "ignored":
    case "blocked":
      return { kind: "failed", errorCode: `delivery_${item.state}`, retryable: false };
    case "sent":
    case "pending":
    case "retrying":
      return null;
  }
}

/** Failures a retry cannot cure: the Space or the right to invite is gone, or the message is too long. */
const FINAL_CODES: ReadonlySet<string> = new Set([
  "scoped_not_found",
  "scoped_not_member",
  "scoped_rejected",
  "scoped_invalid_input",
  "packet_payload_too_large",
]);

export function createInviteFlow(deps: InviteFlowDeps): InviteFlow {
  const store = createStore<InviteFlowState>()(() => IDLE_INVITE_FLOW_STATE);
  /** The invite made for each person, kept so a resend does not make a second one. */
  const made = new Map<string, { linkText: string; inviteOperationId: string; madeAtMs: number }>();
  /** Invites revoked in this session: never reused, whatever answer arrives late. */
  const revoked = new Set<string>();
  const waiting: string[] = [];
  const watchers = new Map<string, () => void>();
  let running = 0;
  let attached = 0;
  let hold: ReturnType<typeof setTimeout> | null = null;
  let refreshing = false;
  let refreshAgain = false;
  let disposed = false;

  const read = () => store.getState();

  function patchRow(accountId: string, patch: Partial<InviteRow>): void {
    store.setState((state) => {
      let delivery = state.delivery;
      const rows = state.rows.map((row) => {
        if (row.person.accountId !== accountId) return row;
        const next = { ...row, ...patch };
        if (next.inviteOperationId !== null) {
          delivery = recordDelivery(delivery, next.inviteOperationId, {
            status: next.status.kind,
            deliveryId: next.deliveryId,
          });
        }
        return next;
      });
      return { rows, delivery };
    });
  }

  function rowOf(accountId: string): InviteRow | undefined {
    return read().rows.find((row) => row.person.accountId === accountId);
  }

  /** Adds `person`'s row, or replaces the row they already have, and keeps the delivery evidence. */
  function putRow(person: InvitePerson, patch: Partial<InviteRow>): void {
    store.setState((state) => {
      const existing = state.rows.find((row) => row.person.accountId === person.accountId);
      const next: InviteRow = {
        ...(existing ?? {
          person,
          status: { kind: "sending" },
          inviteOperationId: null,
          deliveryId: null,
          attempt: 0,
        }),
        ...patch,
      };
      const rows = existing === undefined
        ? [...state.rows, next]
        : state.rows.map((row) => (row.person.accountId === person.accountId ? next : row));
      const delivery = next.inviteOperationId === null
        ? state.delivery
        : recordDelivery(state.delivery, next.inviteOperationId, {
            status: next.status.kind,
            deliveryId: next.deliveryId,
          });
      return { rows, delivery };
    });
  }

  /** Whether the send of `attempt` for `accountId` is still the row's current one. */
  function current(accountId: string, attempt: number): boolean {
    return !disposed && rowOf(accountId)?.attempt === attempt;
  }

  function cancelHold(): void {
    if (hold === null) return;
    clearTimeout(hold);
    hold = null;
  }

  function release(accountId: string): void {
    watchers.get(accountId)?.();
    watchers.delete(accountId);
  }

  function releaseAll(): void {
    for (const accountId of [...watchers.keys()]) release(accountId);
  }

  function leave(): void {
    cancelHold();
    const state = read();
    if (state.phase !== "sending") return;
    const again = state.rows
      .filter((row) => row.status.kind === "failed" && row.status.retryable)
      .map((row) => row.person);
    const detached = attached === 0;
    store.setState({ phase: "compose", chosen: again, finished: true, carried: detached });
    if (detached) {
      releaseAll();
      deps.notify(summarizeInvites(state.rows, state.skipped));
    }
  }

  /** Called after every change to a row: returns to the picker once the run has settled. */
  function settled(): void {
    const state = read();
    if (disposed) return;
    // A row's own send has no view to return to; with the dialog closed there is nobody left to
    // show its delivery to either.
    if (state.phase !== "sending") {
      if (attached === 0) releaseAll();
      return;
    }
    if (state.rows.some((row) => row.status.kind === "sending")) {
      cancelHold();
      return;
    }
    const failed = state.rows.some((row) => row.status.kind === "failed");
    if (attached === 0) {
      leave();
    } else if (failed) {
      cancelHold();
    } else if (hold === null) {
      hold = setTimeout(() => {
        hold = null;
        leave();
      }, RETURN_HOLD_MS);
    }
  }

  /** Reads the outbox and settles every queued invite it has news of. */
  async function refresh(): Promise<void> {
    if (refreshing) {
      refreshAgain = true;
      return;
    }
    refreshing = true;
    try {
      do {
        refreshAgain = false;
        let items: readonly ActivityItemSnapshot[];
        try {
          items = await deps.readActivity();
        } catch {
          // The evidence is unavailable now: the rows keep what was proven.
          break;
        }
        if (disposed) break;
        for (const row of read().rows) {
          if (row.status.kind !== "queued" || row.deliveryId === null) continue;
          const item = items.find(
            (entry) => entry.direction === "outgoing" && entry.deliveryId === row.deliveryId,
          );
          const next = item === undefined ? null : inviteStatusFromActivity(item);
          if (next === null) continue;
          patchRow(row.person.accountId, { status: next });
          release(row.person.accountId);
        }
        settled();
      } while (refreshAgain);
    } finally {
      refreshing = false;
    }
  }

  function watch(accountId: string): void {
    if (watchers.has(accountId)) return;
    watchers.set(
      accountId,
      deps.watchDeliveries(deps.localAccountId, accountId, () => void refresh()),
    );
    // The receipt may be in already.
    void refresh();
  }

  function fail(accountId: string, attempt: number, errorCode: string): void {
    if (!current(accountId, attempt)) return;
    release(accountId);
    patchRow(accountId, {
      status: { kind: "failed", errorCode, retryable: !FINAL_CODES.has(errorCode) },
    });
    // A row's own send has no picker left to show its failure when the dialog is closed; the
    // summary path covers a run, this covers the one person who was invited from their row.
    if (attached === 0 && read().phase === "compose") {
      const person = rowOf(accountId)?.person;
      if (person !== undefined) deps.notifyPersonFailure?.(person.name, errorCode);
    }
    settled();
  }

  /** The invite for `accountId`: the one already made while it is fresh, else a new one. */
  async function inviteFor(accountId: string): Promise<CreateInviteResult> {
    const kept = made.get(accountId);
    if (
      kept !== undefined &&
      !revoked.has(kept.inviteOperationId) &&
      deps.now() - kept.madeAtMs < INVITE_REUSE_MS
    ) {
      return { ok: true, linkText: kept.linkText, inviteOperationId: kept.inviteOperationId };
    }
    let result: CreateInviteResult;
    try {
      result = await deps.createInvite(accountId);
    } catch (error) {
      return { ok: false, errorCode: commandErrorCode(error) };
    }
    if (result.ok && !revoked.has(result.inviteOperationId)) {
      made.set(accountId, {
        linkText: result.linkText,
        inviteOperationId: result.inviteOperationId,
        madeAtMs: deps.now(),
      });
    }
    return result;
  }

  async function send(accountId: string): Promise<void> {
    const row = rowOf(accountId);
    if (row === undefined) return;
    const attempt = row.attempt + 1;
    patchRow(accountId, { attempt, status: { kind: "sending" } });
    const invite = await inviteFor(accountId);
    if (!current(accountId, attempt)) return;
    if (!invite.ok) {
      fail(accountId, attempt, invite.errorCode);
      return;
    }
    patchRow(accountId, { inviteOperationId: invite.inviteOperationId });
    if (revoked.has(invite.inviteOperationId)) {
      fail(accountId, attempt, INVITE_REVOKED_CODE);
      return;
    }
    let response: PacketDeliveryResponse;
    try {
      response = await deps.sendMessage(accountId, invite.linkText);
    } catch (error) {
      fail(accountId, attempt, commandErrorCode(error));
      return;
    }
    if (!current(accountId, attempt)) return;
    if (response.snapshot !== null) deps.adoptSnapshot(response.snapshot);
    const delivered = response.receiptVerified;
    patchRow(accountId, {
      deliveryId: response.deliveryId,
      status: delivered ? { kind: "delivered" } : { kind: "queued" },
    });
    if (!delivered) watch(accountId);
    settled();
  }

  function pump(): void {
    while (!disposed && running < CONCURRENT_INVITES && waiting.length > 0) {
      const accountId = waiting.shift();
      if (accountId === undefined) return;
      running += 1;
      void send(accountId).finally(() => {
        running -= 1;
        pump();
      });
    }
  }

  function retry(accountId: string): "retrying" | "skipped" | "unknown" {
    const row = rowOf(accountId);
    if (row === undefined || row.status.kind !== "failed" || !row.status.retryable) {
      return "unknown";
    }
    // A retry from the picker is a new edit: the earlier run's summary no longer stands.
    if (read().phase === "compose") {
      store.setState({ skipped: [], finished: false, carried: false });
    }
    const reason = deps.eligibility(accountId);
    if (reason !== "ok") {
      patchRow(accountId, {
        status: { kind: "failed", errorCode: INVITE_SKIPPED_CODES[reason], retryable: false },
      });
      settled();
      return "skipped";
    }
    cancelHold();
    patchRow(accountId, { status: { kind: "sending" } });
    waiting.push(accountId);
    pump();
    return "retrying";
  }

  return {
    store,
    choose(person) {
      const state = read();
      if (state.phase !== "compose") return;
      if (state.chosen.some((entry) => entry.accountId === person.accountId)) return;
      store.setState({
        chosen: [...state.chosen, { accountId: person.accountId, name: person.name }],
        skipped: [],
        finished: false,
        carried: false,
      });
    },
    unchoose(accountId) {
      const state = read();
      if (state.phase !== "compose") return;
      store.setState({
        chosen: state.chosen.filter((person) => person.accountId !== accountId),
        skipped: [],
        finished: false,
        carried: false,
      });
    },
    start() {
      const state = read();
      if (state.phase !== "compose") return "busy";
      // A row's own send is still going: the run would replace the row it is writing to.
      if (state.rows.some((row) => row.status.kind === "sending")) return "busy";
      const invitable: InvitePerson[] = [];
      const skipped: SkippedInvite[] = [];
      for (const person of state.chosen) {
        const reason = deps.eligibility(person.accountId);
        if (reason === "ok") invitable.push(person);
        else skipped.push({ person, reason });
      }
      if (invitable.length === 0) {
        if (skipped.length === 0) return "nothing";
        // Everyone chosen joined or lost the friendship since: say so, and pick again.
        store.setState({ chosen: [], skipped, finished: false, carried: false });
        return "nothing";
      }
      releaseAll();
      waiting.length = 0;
      store.setState({
        phase: "sending",
        chosen: [],
        skipped,
        finished: false,
        carried: false,
        rows: invitable.map((person) => ({
          person,
          status: { kind: "sending" },
          inviteOperationId: null,
          deliveryId: null,
          attempt: 0,
        })),
      });
      waiting.push(...invitable.map((person) => person.accountId));
      pump();
      return "started";
    },
    invitePerson(person) {
      const state = read();
      if (state.phase !== "compose") return "busy";
      const row = rowOf(person.accountId);
      if (row !== undefined && row.status.kind !== "failed") return "busy";
      store.setState({
        chosen: state.chosen.filter((entry) => entry.accountId !== person.accountId),
        skipped: [],
        finished: false,
        carried: false,
      });
      const reason = deps.eligibility(person.accountId);
      if (reason !== "ok") {
        putRow(person, {
          status: { kind: "failed", errorCode: INVITE_SKIPPED_CODES[reason], retryable: false },
        });
        return "nothing";
      }
      putRow(person, {
        status: { kind: "sending" },
        attempt: row?.attempt ?? 0,
        inviteOperationId: row?.inviteOperationId ?? null,
        deliveryId: row?.deliveryId ?? null,
      });
      waiting.push(person.accountId);
      pump();
      return "started";
    },
    retry,
    retryAll() {
      for (const row of read().rows) {
        if (row.status.kind === "failed" && row.status.retryable) retry(row.person.accountId);
      }
    },
    back() {
      const state = read();
      if (state.phase !== "sending" || state.rows.some((row) => row.status.kind === "sending")) return;
      leave();
    },
    dismissSummary() {
      if (read().phase === "compose") store.setState({ skipped: [], finished: false, carried: false });
    },
    forgetInvite(inviteOperationId) {
      revoked.add(inviteOperationId);
      for (const [accountId, kept] of made) {
        if (kept.inviteOperationId === inviteOperationId) made.delete(accountId);
      }
    },
    attach() {
      attached += 1;
      const state = read();
      const sending = state.rows.some((row) => row.status.kind === "sending");
      if (state.phase === "compose" && !state.carried && !sending) {
        releaseAll();
        store.setState({ ...IDLE_INVITE_FLOW_STATE, delivery: state.delivery });
      } else {
        store.setState({ carried: false });
      }
      let open = true;
      return () => {
        if (!open) return;
        open = false;
        attached -= 1;
        if (attached > 0) return;
        if (read().phase === "compose") releaseAll();
        else settled();
      };
    },
    dispose() {
      disposed = true;
      cancelHold();
      releaseAll();
      waiting.length = 0;
    },
  };
}
