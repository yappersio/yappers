import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { ActivityItemSnapshot, PacketDeliveryResponse } from "../../bridge/backend";
import { detectSpaceInviteLinkMessage } from "../messages/messagePresentation";

import type { InviteEligibility, InvitePerson } from "./inviteCandidates";
import {
  createInviteFlow,
  INVITE_LIFETIME_MS,
  INVITE_REUSE_MS,
  INVITE_REVOKED_CODE,
  inviteStatusFromActivity,
  recordDelivery,
  RETURN_HOLD_MS,
  summarizeInvites,
  type CreateInviteResult,
  type InviteFlow,
  type InviteFlowDeps,
  type InviteStatus,
  type InviteSummary,
} from "./inviteFlow";

const LOCAL = "1".repeat(64);
const AIKO: InvitePerson = { accountId: "a".repeat(64), name: "Aiko" };
const KENJI: InvitePerson = { accountId: "b".repeat(64), name: "Kenji" };
const ELIF: InvitePerson = { accountId: "c".repeat(64), name: "Elif" };
const MERT: InvitePerson = { accountId: "d".repeat(64), name: "Mert" };
const SOFIA: InvitePerson = { accountId: "e".repeat(64), name: "Sofia" };

function deliveryOf(person: InvitePerson): string {
  return `delivery-${person.name}`;
}

function response(
  accountId: string,
  overrides: Partial<PacketDeliveryResponse> = {},
): PacketDeliveryResponse {
  const name = [AIKO, KENJI, ELIF, MERT, SOFIA].find((person) => person.accountId === accountId)?.name;
  return {
    revision: 1,
    snapshot: null,
    accountId: LOCAL,
    peerAccountId: accountId,
    deliveryId: `delivery-${name ?? "someone"}`,
    packetId: "packet",
    // The desktop's send path always answers this way: the message is in the outbox.
    deliveryPath: "deferred",
    receiptVerified: false,
    outboxPending: true,
    deliveryStateDegraded: false,
    snapshotRefreshFailed: false,
    ...overrides,
  };
}

function activityItem(
  person: InvitePerson,
  state: ActivityItemSnapshot["state"],
  direction: ActivityItemSnapshot["direction"] = "outgoing",
): ActivityItemSnapshot {
  return {
    deliveryId: deliveryOf(person),
    packetId: "packet",
    localDeviceId: "device",
    localDeviceGeneration: 1,
    direction,
    peerAccountId: person.accountId,
    deliveryRevision: 1,
    packetKind: "generic",
    contentType: "text/plain",
    byteCount: 10,
    createdAtMs: 0,
    state,
    localDelivery: null,
    issue: { reason: "none", source: "unknown", retryAvailable: false, cancelAvailable: false,
      needsUserAction: false, recovery: "none" },
  };
}

/** Lets every promise the flow awaits settle (timers stay where they are). */
async function settle(): Promise<void> {
  for (let turn = 0; turn < 40; turn += 1) await Promise.resolve();
}

/** A flow with its dialog open (`attach`), unless `open: false`; `close` is the dialog closing. */
function harness(overrides: Partial<InviteFlowDeps> = {}, options: { open?: boolean } = {}) {
  let now = 1_000_000;
  let activity: ActivityItemSnapshot[] = [];
  const created: string[] = [];
  const sent: { to: string; text: string }[] = [];
  const watchers = new Map<string, () => void>();
  const released: string[] = [];
  const notified: InviteSummary[] = [];
  const notifiedFailures: { name: string; errorCode: string }[] = [];
  const adopted: unknown[] = [];
  const deps: InviteFlowDeps = {
    localAccountId: LOCAL,
    async createInvite(accountId) {
      created.push(accountId);
      return {
        ok: true,
        linkText: `yapinvite1:${accountId.slice(0, 4)}-${created.length}`,
        inviteOperationId: `invite-${accountId.slice(0, 4)}-${created.length}`,
      };
    },
    async sendMessage(accountId, text) {
      sent.push({ to: accountId, text });
      return response(accountId);
    },
    async readActivity() {
      return activity;
    },
    watchDeliveries(_local, peer, onChange) {
      watchers.set(peer, onChange);
      return () => {
        watchers.delete(peer);
        released.push(peer);
      };
    },
    eligibility: () => "ok",
    adoptSnapshot: (snapshot) => adopted.push(snapshot),
    now: () => now,
    notify: (summary) => notified.push(summary),
    notifyPersonFailure: (name, errorCode) => notifiedFailures.push({ name, errorCode }),
    ...overrides,
  };
  const flow = createInviteFlow(deps);
  const close = options.open === false ? () => undefined : flow.attach();
  return {
    flow,
    close,
    created,
    sent,
    watchers,
    released,
    notified,
    notifiedFailures,
    adopted,
    setActivity: (items: ActivityItemSnapshot[]) => {
      activity = items;
    },
    /** The outbox news reaches every conversation being watched. */
    announce: async () => {
      for (const onChange of [...watchers.values()]) onChange();
      await settle();
    },
    advance: (ms: number) => {
      now += ms;
    },
  };
}

function choose(flow: InviteFlow, ...people: InvitePerson[]): void {
  for (const person of people) flow.choose(person);
}

function statusOf(flow: InviteFlow, person: InvitePerson): InviteStatus | undefined {
  return flow.store.getState().rows.find((row) => row.person.accountId === person.accountId)?.status;
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("choosing people", () => {
  it("keeps the order of the picks and never a person twice", () => {
    const { flow } = harness();
    choose(flow, AIKO, KENJI, AIKO);
    expect(flow.store.getState().chosen).toEqual([AIKO, KENJI]);
    flow.unchoose(AIKO.accountId);
    expect(flow.store.getState().chosen).toEqual([KENJI]);
  });

  it("starts nothing when no one is chosen", () => {
    const { flow, created } = harness();
    expect(flow.start()).toBe("nothing");
    expect(flow.store.getState().phase).toBe("compose");
    expect(created).toEqual([]);
  });
});

describe("a run: each person gets their own invite, as a direct message", () => {
  it("makes one invite per person and sends each their own link", async () => {
    const { flow, created, sent } = harness();
    choose(flow, AIKO, KENJI);
    expect(flow.start()).toBe("started");
    expect(flow.store.getState().phase).toBe("sending");
    expect(flow.store.getState().chosen).toEqual([]);
    expect(statusOf(flow, AIKO)).toEqual({ kind: "sending" });
    expect(statusOf(flow, KENJI)).toEqual({ kind: "sending" });
    await settle();
    expect(created.sort()).toEqual([AIKO.accountId, KENJI.accountId]);
    expect(sent.map((message) => message.to).sort()).toEqual([AIKO.accountId, KENJI.accountId]);
    expect(new Set(sent.map((message) => message.text)).size).toBe(2);
    for (const message of sent) expect(message.text.startsWith("yapinvite1:")).toBe(true);
  });

  it("sends the link alone, which is what makes the DM timeline show its Join card", async () => {
    const { flow, sent } = harness();
    choose(flow, AIKO);
    flow.start();
    await settle();
    expect(sent).toHaveLength(1);
    const text = sent[0]?.text ?? "";
    expect(detectSpaceInviteLinkMessage(text)).toEqual({ kind: "invite", link: text });
  });

  it("adopts the snapshot a send answers with", async () => {
    const snapshot = { revision: 9 } as never;
    const { flow, adopted } = harness({
      async sendMessage(accountId) {
        return response(accountId, { snapshot });
      },
    });
    choose(flow, AIKO);
    flow.start();
    await settle();
    expect(adopted).toEqual([snapshot]);
  });

  it("handles at most four people at once and takes the rest as those finish", async () => {
    const gates: (() => void)[] = [];
    let inFlight = 0;
    let peak = 0;
    const { flow } = harness({
      async createInvite(accountId) {
        inFlight += 1;
        peak = Math.max(peak, inFlight);
        await new Promise<void>((resolve) => gates.push(resolve));
        inFlight -= 1;
        return {
          ok: true,
          linkText: `yapinvite1:${accountId.slice(0, 4)}`,
          inviteOperationId: `invite-${accountId.slice(0, 4)}`,
        };
      },
    });
    choose(flow, AIKO, KENJI, ELIF, MERT, SOFIA);
    flow.start();
    await settle();
    expect(gates).toHaveLength(4);
    gates.shift()?.();
    await settle();
    expect(gates).toHaveLength(4);
    expect(peak).toBe(4);
  });
});

describe("one friend at a time from the picker (#74)", () => {
  it("invites one person without leaving the picker, and says Sent once the outbox holds it", async () => {
    const { flow, created, sent } = harness();
    expect(flow.invitePerson(AIKO)).toBe("started");
    expect(flow.store.getState().phase).toBe("compose");
    expect(statusOf(flow, AIKO)).toEqual({ kind: "sending" });
    await settle();
    expect(created).toEqual([AIKO.accountId]);
    expect(sent).toHaveLength(1);
    expect(statusOf(flow, AIKO)).toEqual({ kind: "queued" });
    expect(flow.store.getState().phase).toBe("compose");
  });

  it("does not send a second invite while one is in flight or already out", async () => {
    const gates: (() => void)[] = [];
    let made = 0;
    const { flow, sent } = harness({
      async createInvite(accountId) {
        made += 1;
        await new Promise<void>((resolve) => gates.push(resolve));
        return {
          ok: true,
          linkText: `yapinvite1:${accountId.slice(0, 4)}`,
          inviteOperationId: `invite-${accountId.slice(0, 4)}`,
        };
      },
    });
    expect(flow.invitePerson(AIKO)).toBe("started");
    expect(flow.invitePerson(AIKO)).toBe("busy");
    gates[0]?.();
    await settle();
    expect(flow.invitePerson(AIKO)).toBe("busy");
    expect(made).toBe(1);
    expect(sent).toHaveLength(1);
  });

  it("does not start a multi-person run while a row's own invite is in flight", async () => {
    const gates: (() => void)[] = [];
    const { flow } = harness({
      async createInvite(accountId) {
        await new Promise<void>((resolve) => gates.push(resolve));
        return {
          ok: true,
          linkText: `yapinvite1:${accountId.slice(0, 4)}`,
          inviteOperationId: `invite-${accountId.slice(0, 4)}`,
        };
      },
    });
    flow.invitePerson(AIKO);
    choose(flow, KENJI);
    expect(flow.start()).toBe("busy");
    gates[0]?.();
    await settle();
    expect(flow.start()).toBe("started");
    expect(flow.store.getState().rows.map((row) => row.person.name)).toEqual(["Kenji"]);
    await settle();
  });

  it("leaves a friend who joined meanwhile out, and says why on their row", () => {
    const { flow, created } = harness({ eligibility: () => "member" });
    expect(flow.invitePerson(AIKO)).toBe("nothing");
    expect(statusOf(flow, AIKO)).toEqual({
      kind: "failed",
      errorCode: "invite_already_member",
      retryable: false,
    });
    expect(created).toEqual([]);
  });

  it("retries a failed row from the picker without making a second invite", async () => {
    let refuse = true;
    const texts: string[] = [];
    const { flow, created } = harness({
      async sendMessage(accountId, text) {
        texts.push(text);
        if (refuse) throw { code: "packet_delivery_failed" };
        return response(accountId);
      },
    });
    flow.invitePerson(AIKO);
    await settle();
    expect(statusOf(flow, AIKO)).toEqual({
      kind: "failed",
      errorCode: "packet_delivery_failed",
      retryable: true,
    });
    refuse = false;
    expect(flow.retry(AIKO.accountId)).toBe("retrying");
    await settle();
    expect(statusOf(flow, AIKO)).toEqual({ kind: "queued" });
    expect(created).toEqual([AIKO.accountId]);
    expect(texts).toHaveLength(2);
    expect(texts[1]).toBe(texts[0]);
  });

  it("turns a row from Sent to failed, with the reason, when the outbox gives up", async () => {
    const { flow, setActivity, announce } = harness();
    flow.invitePerson(AIKO);
    await settle();
    expect(statusOf(flow, AIKO)).toEqual({ kind: "queued" });
    setActivity([activityItem(AIKO, "expired")]);
    await announce();
    expect(statusOf(flow, AIKO)).toEqual({
      kind: "failed",
      errorCode: "delivery_expired",
      retryable: true,
    });
  });

  it("gives a targeted invite the owner's thirty days, and reuses it while a day is left", () => {
    const day = 24 * 60 * 60 * 1000;
    expect(INVITE_LIFETIME_MS).toBe(30 * day);
    expect(INVITE_REUSE_MS).toBe(29 * day);
  });
});

describe("what a row may claim", () => {
  it("reads queued once the outbox holds the message, and delivered only on a receipt", async () => {
    const { flow, watchers, setActivity, announce } = harness();
    choose(flow, AIKO);
    flow.start();
    await settle();
    expect(statusOf(flow, AIKO)).toEqual({ kind: "queued" });
    expect(watchers.has(AIKO.accountId)).toBe(true);

    // The outbox has tried and is waiting: still queued, and no claim of delivery.
    setActivity([activityItem(AIKO, "retrying")]);
    await announce();
    expect(statusOf(flow, AIKO)).toEqual({ kind: "queued" });
    // "sent" is not receipt evidence.
    setActivity([activityItem(AIKO, "sent")]);
    await announce();
    expect(statusOf(flow, AIKO)).toEqual({ kind: "queued" });

    setActivity([activityItem(AIKO, "received")]);
    await announce();
    expect(statusOf(flow, AIKO)).toEqual({ kind: "delivered" });
  });

  it("finds a receipt that was already in when the message was queued", async () => {
    const { flow, setActivity } = harness();
    setActivity([activityItem(AIKO, "received")]);
    choose(flow, AIKO);
    flow.start();
    await settle();
    expect(statusOf(flow, AIKO)).toEqual({ kind: "delivered" });
  });

  it("takes a verified receipt in the response itself as delivery", async () => {
    const { flow, watchers } = harness({
      async sendMessage(accountId) {
        return response(accountId, { deliveryPath: "direct_receipt", receiptVerified: true, outboxPending: false });
      },
    });
    choose(flow, AIKO);
    flow.start();
    await settle();
    expect(statusOf(flow, AIKO)).toEqual({ kind: "delivered" });
    expect(watchers.size).toBe(0);
  });

  it("watches only the queued people, and lets go of each as it settles", async () => {
    const { flow, watchers, released, setActivity, announce } = harness();
    choose(flow, AIKO, KENJI);
    flow.start();
    await settle();
    expect([...watchers.keys()].sort()).toEqual([AIKO.accountId, KENJI.accountId]);
    setActivity([activityItem(AIKO, "received")]);
    await announce();
    expect(released).toEqual([AIKO.accountId]);
    expect([...watchers.keys()]).toEqual([KENJI.accountId]);
  });

  it("ignores the activity of another conversation's delivery and of an incoming message", async () => {
    const { flow, setActivity, announce } = harness();
    choose(flow, AIKO);
    flow.start();
    await settle();
    setActivity([activityItem(AIKO, "received", "incoming"), activityItem(KENJI, "received")]);
    await announce();
    expect(statusOf(flow, AIKO)).toEqual({ kind: "queued" });
  });

  it("keeps what was proven when the outbox cannot be read", async () => {
    const { flow, announce } = harness({
      async readActivity() {
        throw { code: "store_unavailable" };
      },
    });
    choose(flow, AIKO);
    flow.start();
    await settle();
    await announce();
    expect(statusOf(flow, AIKO)).toEqual({ kind: "queued" });
  });

  it("maps the outbox's own verdicts (pure)", () => {
    expect(inviteStatusFromActivity(activityItem(AIKO, "received"))).toEqual({ kind: "delivered" });
    for (const state of ["failed", "expired", "unavailable"] as const) {
      expect(inviteStatusFromActivity(activityItem(AIKO, state))).toEqual({
        kind: "failed",
        errorCode: `delivery_${state}`,
        retryable: true,
      });
    }
    for (const state of ["ignored", "blocked"] as const) {
      expect(inviteStatusFromActivity(activityItem(AIKO, state))).toEqual({
        kind: "failed",
        errorCode: `delivery_${state}`,
        retryable: false,
      });
    }
    for (const state of ["sent", "pending", "retrying"] as const) {
      expect(inviteStatusFromActivity(activityItem(AIKO, state))).toBeNull();
    }
  });

  it("fails a queued invite the outbox gave up on", async () => {
    const { flow, setActivity, announce } = harness();
    choose(flow, AIKO, KENJI);
    flow.start();
    await settle();
    setActivity([activityItem(AIKO, "expired"), activityItem(KENJI, "blocked")]);
    await announce();
    expect(statusOf(flow, AIKO)).toEqual({ kind: "failed", errorCode: "delivery_expired", retryable: true });
    expect(statusOf(flow, KENJI)).toEqual({ kind: "failed", errorCode: "delivery_blocked", retryable: false });
  });
});

describe("failures and retry", () => {
  it("fails a person whose invite could not be made, and a retry makes it", async () => {
    let fail = true;
    let made = 0;
    const { flow } = harness({
      async createInvite(accountId) {
        made += 1;
        if (fail) return { ok: false, errorCode: "scoped_network_unavailable" } satisfies CreateInviteResult;
        return {
          ok: true,
          linkText: `yapinvite1:${accountId.slice(0, 4)}`,
          inviteOperationId: `invite-${accountId.slice(0, 4)}`,
        };
      },
    });
    choose(flow, AIKO);
    flow.start();
    await settle();
    expect(statusOf(flow, AIKO)).toEqual({
      kind: "failed",
      errorCode: "scoped_network_unavailable",
      retryable: true,
    });
    fail = false;
    expect(flow.retry(AIKO.accountId)).toBe("retrying");
    expect(statusOf(flow, AIKO)).toEqual({ kind: "sending" });
    await settle();
    expect(statusOf(flow, AIKO)).toEqual({ kind: "queued" });
    expect(made).toBe(2);
  });

  it("surfaces a row's failure as a toast when the dialog is closed", async () => {
    const { flow, close, notifiedFailures } = harness({
      async createInvite() {
        return { ok: false, errorCode: "scoped_internal" };
      },
    });
    flow.invitePerson(AIKO);
    close();
    await settle();
    expect(notifiedFailures).toEqual([{ name: "Aiko", errorCode: "scoped_internal" }]);
  });

  it("fails a refused message, and the retry sends the same invite again, not a second one", async () => {
    let refuse = true;
    const texts: string[] = [];
    const { flow, created } = harness({
      async sendMessage(accountId, text) {
        texts.push(text);
        if (refuse) throw { code: "packet_delivery_failed" };
        return response(accountId);
      },
    });
    choose(flow, AIKO);
    flow.start();
    await settle();
    expect(statusOf(flow, AIKO)).toEqual({ kind: "failed", errorCode: "packet_delivery_failed", retryable: true });
    refuse = false;
    flow.retry(AIKO.accountId);
    await settle();
    expect(statusOf(flow, AIKO)).toEqual({ kind: "queued" });
    expect(created).toEqual([AIKO.accountId]);
    expect(texts).toHaveLength(2);
    expect(texts[1]).toBe(texts[0]);
  });

  it("makes a new invite when the retry comes after the old one is nearly out of life", async () => {
    let refuse = true;
    const texts: string[] = [];
    const { flow, created, advance } = harness({
      async sendMessage(accountId, text) {
        texts.push(text);
        if (refuse) throw { code: "packet_delivery_failed" };
        return response(accountId);
      },
    });
    choose(flow, AIKO);
    flow.start();
    await settle();
    refuse = false;
    advance(INVITE_REUSE_MS + 1);
    flow.retry(AIKO.accountId);
    await settle();
    expect(created).toEqual([AIKO.accountId, AIKO.accountId]);
    expect(texts).toEqual(["yapinvite1:aaaa-1", "yapinvite1:aaaa-2"]);
  });

  it("reuses the invite made for a person in an earlier run while it is fresh", async () => {
    const { flow, created, sent } = harness();
    choose(flow, AIKO);
    flow.start();
    await settle();
    vi.advanceTimersByTime(RETURN_HOLD_MS);
    choose(flow, AIKO);
    flow.start();
    await settle();
    expect(created).toEqual([AIKO.accountId]);
    expect(sent).toHaveLength(2);
    expect(sent[1]?.text).toBe(sent[0]?.text);
  });

  it("offers no retry for a failure a retry cannot cure", async () => {
    let made = 0;
    const { flow } = harness({
      async createInvite() {
        made += 1;
        return { ok: false, errorCode: "scoped_rejected" };
      },
    });
    choose(flow, AIKO);
    flow.start();
    await settle();
    expect(statusOf(flow, AIKO)).toEqual({ kind: "failed", errorCode: "scoped_rejected", retryable: false });
    expect(flow.retry(AIKO.accountId)).toBe("unknown");
    expect(made).toBe(1);
  });

  it("does not retry a person who is not failed, or one that is not in the run", async () => {
    const { flow } = harness();
    choose(flow, AIKO);
    flow.start();
    await settle();
    expect(flow.retry(AIKO.accountId)).toBe("unknown");
    expect(flow.retry(KENJI.accountId)).toBe("unknown");
  });

  it("checks again before a retry: a person who joined meanwhile is not invited again", async () => {
    let eligibility: InviteEligibility = "ok";
    let made = 0;
    const { flow } = harness({
      async createInvite() {
        made += 1;
        return { ok: false, errorCode: "scoped_network_unavailable" };
      },
      eligibility: () => eligibility,
    });
    choose(flow, AIKO);
    flow.start();
    await settle();
    eligibility = "member";
    expect(flow.retry(AIKO.accountId)).toBe("skipped");
    expect(statusOf(flow, AIKO)).toEqual({ kind: "failed", errorCode: "invite_already_member", retryable: false });
    expect(made).toBe(1);
  });

  it("takes an invite that could not be made as a failure even when the sender throws", async () => {
    const { flow } = harness({
      async createInvite() {
        throw { code: "device_unlock_failed" };
      },
    });
    choose(flow, AIKO);
    flow.start();
    await settle();
    expect(statusOf(flow, AIKO)).toEqual({ kind: "failed", errorCode: "device_unlock_failed", retryable: true });
  });
});

describe("Invite asks again, and a double press starts one run", () => {
  it("leaves out a friend who joined or was blocked since they were picked, and names why", async () => {
    const { flow, created } = harness({
      eligibility: (accountId) =>
        accountId === KENJI.accountId ? "member" : accountId === ELIF.accountId ? "blocked" : "ok",
    });
    choose(flow, AIKO, KENJI, ELIF);
    expect(flow.start()).toBe("started");
    const state = flow.store.getState();
    expect(state.rows.map((row) => row.person.name)).toEqual(["Aiko"]);
    expect(state.skipped).toEqual([
      { person: KENJI, reason: "member" },
      { person: ELIF, reason: "blocked" },
    ]);
    await settle();
    expect(created).toEqual([AIKO.accountId]);
  });

  it("stays in the picker when everyone chosen was left out", () => {
    const { flow, created } = harness({ eligibility: () => "member" });
    choose(flow, AIKO);
    expect(flow.start()).toBe("nothing");
    const state = flow.store.getState();
    expect(state.phase).toBe("compose");
    expect(state.chosen).toEqual([]);
    expect(state.skipped).toEqual([{ person: AIKO, reason: "member" }]);
    expect(created).toEqual([]);
  });

  it("starts one run for a double press", async () => {
    const { flow, created } = harness();
    choose(flow, AIKO, KENJI);
    expect(flow.start()).toBe("started");
    expect(flow.start()).toBe("busy");
    await settle();
    expect(created).toHaveLength(2);
  });

  it("does not take picks or removals while the sending view is up", () => {
    const { flow } = harness();
    choose(flow, AIKO);
    flow.start();
    flow.choose(KENJI);
    flow.unchoose(AIKO.accountId);
    expect(flow.store.getState().chosen).toEqual([]);
    expect(flow.store.getState().rows).toHaveLength(1);
  });
});

describe("the morph back", () => {
  it("returns to the picker with a summary once everyone went out, after a moment", async () => {
    const { flow } = harness();
    choose(flow, AIKO, KENJI);
    flow.start();
    await settle();
    expect(flow.store.getState().phase).toBe("sending");
    vi.advanceTimersByTime(RETURN_HOLD_MS - 1);
    expect(flow.store.getState().phase).toBe("sending");
    vi.advanceTimersByTime(1);
    const state = flow.store.getState();
    expect(state.phase).toBe("compose");
    expect(state.finished).toBe(true);
    expect(summarizeInvites(state.rows, state.skipped)).toEqual({
      total: 2,
      delivered: 0,
      queued: 2,
      failed: 0,
      skipped: 0,
    });
    expect(state.chosen).toEqual([]);
  });

  it("stays on the sending view while someone failed, and Back returns with them still chosen", async () => {
    const { flow } = harness({
      async sendMessage(accountId) {
        if (accountId === KENJI.accountId) throw { code: "packet_delivery_failed" };
        return response(accountId);
      },
    });
    choose(flow, AIKO, KENJI);
    flow.start();
    await settle();
    vi.advanceTimersByTime(RETURN_HOLD_MS * 3);
    expect(flow.store.getState().phase).toBe("sending");
    flow.back();
    const state = flow.store.getState();
    expect(state.phase).toBe("compose");
    expect(state.chosen).toEqual([KENJI]);
    expect(state.finished).toBe(true);
    expect(summarizeInvites(state.rows, state.skipped)).toMatchObject({ queued: 1, failed: 1 });
  });

  it("does not go back while anyone is still being invited", async () => {
    const gates: (() => void)[] = [];
    const { flow } = harness({
      async createInvite(accountId) {
        await new Promise<void>((resolve) => gates.push(resolve));
        return {
          ok: true,
          linkText: `yapinvite1:${accountId.slice(0, 4)}`,
          inviteOperationId: `invite-${accountId.slice(0, 4)}`,
        };
      },
    });
    choose(flow, AIKO);
    flow.start();
    await settle();
    flow.back();
    expect(flow.store.getState().phase).toBe("sending");
    gates[0]?.();
    await settle();
    flow.back();
    expect(flow.store.getState().phase).toBe("compose");
  });

  it("retries every failed person at once, and returns once they went out", async () => {
    let refuse = true;
    const { flow } = harness({
      async sendMessage(accountId) {
        if (refuse) throw { code: "packet_delivery_failed" };
        return response(accountId);
      },
    });
    choose(flow, AIKO, KENJI);
    flow.start();
    await settle();
    refuse = false;
    flow.retryAll();
    await settle();
    expect(statusOf(flow, AIKO)).toEqual({ kind: "queued" });
    expect(statusOf(flow, KENJI)).toEqual({ kind: "queued" });
    vi.advanceTimersByTime(RETURN_HOLD_MS);
    expect(flow.store.getState().phase).toBe("compose");
  });

  it("keeps the summary live: a queued person who is delivered after the return counts as delivered", async () => {
    const { flow, setActivity, announce } = harness();
    choose(flow, AIKO);
    flow.start();
    await settle();
    vi.advanceTimersByTime(RETURN_HOLD_MS);
    expect(flow.store.getState().phase).toBe("compose");
    setActivity([activityItem(AIKO, "received")]);
    await announce();
    const state = flow.store.getState();
    expect(summarizeInvites(state.rows, state.skipped)).toMatchObject({ delivered: 1, queued: 0 });
  });

  it("clears the summary at the next edit and on dismiss", async () => {
    const { flow } = harness();
    choose(flow, AIKO);
    flow.start();
    await settle();
    vi.advanceTimersByTime(RETURN_HOLD_MS);
    expect(flow.store.getState().finished).toBe(true);
    flow.dismissSummary();
    expect(flow.store.getState().finished).toBe(false);
  });

  it("starts a second run cleanly: the rows are the new ones and the old watchers are let go", async () => {
    const { flow, released } = harness();
    choose(flow, AIKO);
    flow.start();
    await settle();
    vi.advanceTimersByTime(RETURN_HOLD_MS);
    choose(flow, KENJI);
    flow.start();
    expect(released).toEqual([AIKO.accountId]);
    expect(flow.store.getState().rows.map((row) => row.person.name)).toEqual(["Kenji"]);
  });
});

describe("the dialog closed during a row's own send (#74)", () => {
  it("lets the invite finish, and lets go of its delivery watcher", async () => {
    const gates: (() => void)[] = [];
    const { flow, close, released } = harness({
      async createInvite(accountId) {
        await new Promise<void>((resolve) => gates.push(resolve));
        return {
          ok: true,
          linkText: `yapinvite1:${accountId.slice(0, 4)}`,
          inviteOperationId: `invite-${accountId.slice(0, 4)}`,
        };
      },
    });
    flow.invitePerson(AIKO);
    await settle();
    close();
    expect(released).toEqual([]);
    gates[0]?.();
    await settle();
    expect(statusOf(flow, AIKO)).toEqual({ kind: "queued" });
    expect(released).toEqual([AIKO.accountId]);
  });

  it("finds the row's spinner when the dialog opens again mid-send", async () => {
    const gates: (() => void)[] = [];
    const { flow, close } = harness({
      async createInvite(accountId) {
        await new Promise<void>((resolve) => gates.push(resolve));
        return {
          ok: true,
          linkText: `yapinvite1:${accountId.slice(0, 4)}`,
          inviteOperationId: `invite-${accountId.slice(0, 4)}`,
        };
      },
    });
    flow.invitePerson(AIKO);
    await settle();
    close();
    flow.attach();
    expect(flow.store.getState().phase).toBe("compose");
    expect(statusOf(flow, AIKO)).toEqual({ kind: "sending" });
    gates[0]?.();
    await settle();
    expect(statusOf(flow, AIKO)).toEqual({ kind: "queued" });
  });
});

describe("the dialog closed during sending", () => {
  it("lets the run finish, and tells how it ended", async () => {
    const gates: (() => void)[] = [];
    const { flow, notified, close } = harness({
      async createInvite(accountId) {
        await new Promise<void>((resolve) => gates.push(resolve));
        return {
          ok: true,
          linkText: `yapinvite1:${accountId.slice(0, 4)}`,
          inviteOperationId: `invite-${accountId.slice(0, 4)}`,
        };
      },
    });
    choose(flow, AIKO, KENJI);
    flow.start();
    await settle();
    close();
    expect(notified).toEqual([]);
    for (const open of gates) open();
    await settle();
    expect(notified).toEqual([{ total: 2, delivered: 0, queued: 2, failed: 0, skipped: 0 }]);
    expect(flow.store.getState().phase).toBe("compose");
  });

  it("ends the run at once when the last person had failed while the dialog was shown", async () => {
    const { flow, notified, close } = harness({
      async sendMessage() {
        throw { code: "packet_delivery_failed" };
      },
    });
    choose(flow, AIKO);
    flow.start();
    await settle();
    expect(flow.store.getState().phase).toBe("sending");
    close();
    expect(notified).toEqual([{ total: 1, delivered: 0, queued: 0, failed: 1, skipped: 0 }]);
    expect(flow.store.getState().phase).toBe("compose");
  });

  it("keeps the people who failed for the next opening, with the summary", async () => {
    const { flow, close } = harness({
      async sendMessage() {
        throw { code: "packet_delivery_failed" };
      },
    });
    choose(flow, AIKO);
    flow.start();
    await settle();
    close();
    const reopen = flow.attach();
    const state = flow.store.getState();
    expect(state.chosen).toEqual([AIKO]);
    expect(state.finished).toBe(true);
    reopen();
    // A third opening starts empty.
    flow.attach();
    expect(flow.store.getState().chosen).toEqual([]);
    expect(flow.store.getState().finished).toBe(false);
  });

  it("finds the sending view when the dialog opens again mid-run", async () => {
    const gates: (() => void)[] = [];
    const { flow, close } = harness({
      async createInvite(accountId) {
        await new Promise<void>((resolve) => gates.push(resolve));
        return {
          ok: true,
          linkText: `yapinvite1:${accountId.slice(0, 4)}`,
          inviteOperationId: `invite-${accountId.slice(0, 4)}`,
        };
      },
    });
    choose(flow, AIKO);
    flow.start();
    close();
    flow.attach();
    expect(flow.store.getState().phase).toBe("sending");
    expect(statusOf(flow, AIKO)).toEqual({ kind: "sending" });
  });

  it("opens with an empty picker after a visit that only chose people", () => {
    const { flow, close } = harness();
    choose(flow, AIKO);
    close();
    flow.attach();
    expect(flow.store.getState().chosen).toEqual([]);
  });

  it("lets go of the watchers when the dialog closes on the picker", async () => {
    const { flow, released, close } = harness();
    choose(flow, AIKO);
    flow.start();
    await settle();
    vi.advanceTimersByTime(RETURN_HOLD_MS);
    close();
    expect(released).toEqual([AIKO.accountId]);
  });
});

describe("disposing", () => {
  it("drops every late answer and every timer", async () => {
    const gates: (() => void)[] = [];
    const { flow, notified } = harness({
      async createInvite(accountId) {
        await new Promise<void>((resolve) => gates.push(resolve));
        return {
          ok: true,
          linkText: `yapinvite1:${accountId.slice(0, 4)}`,
          inviteOperationId: `invite-${accountId.slice(0, 4)}`,
        };
      },
    });
    choose(flow, AIKO);
    flow.start();
    await settle();
    flow.dispose();
    gates[0]?.();
    await settle();
    expect(statusOf(flow, AIKO)).toEqual({ kind: "sending" });
    vi.advanceTimersByTime(RETURN_HOLD_MS * 2);
    expect(notified).toEqual([]);
  });
});

describe("each invite's message, by the invite it carries (T69)", () => {
  it("pairs the signed invite with its real delivery and keeps that for the session", async () => {
    const { flow, close } = harness();
    choose(flow, AIKO);
    flow.start();
    await settle();
    const row = flow.store.getState().rows[0];
    expect(row?.inviteOperationId).toBe("invite-aaaa-1");
    expect(row?.deliveryId).toBe(deliveryOf(AIKO));
    expect(flow.store.getState().delivery).toEqual({
      "invite-aaaa-1": { status: "queued", deliveryId: deliveryOf(AIKO) },
    });
    vi.advanceTimersByTime(RETURN_HOLD_MS);
    close();
    flow.attach();
    // A new visit starts with an empty picker, but what this session saw is still known.
    expect(flow.store.getState().rows).toEqual([]);
    expect(flow.store.getState().delivery["invite-aaaa-1"]?.status).toBe("queued");
  });

  it("claims no delivery for an invite whose message never went out", async () => {
    const { flow } = harness({
      async sendMessage() {
        throw { code: "packet_delivery_failed" };
      },
    });
    choose(flow, AIKO);
    flow.start();
    await settle();
    expect(flow.store.getState().delivery).toEqual({
      "invite-aaaa-1": { status: "failed", deliveryId: null },
    });
  });

  it("keeps the evidence bounded, newest kept", () => {
    let delivery = {};
    for (let index = 0; index < 300; index += 1) {
      delivery = recordDelivery(delivery, `invite-${index}`, { status: "queued", deliveryId: null });
    }
    expect(Object.keys(delivery)).toHaveLength(256);
    expect(Object.keys(delivery)).toContain("invite-299");
    expect(Object.keys(delivery)).not.toContain("invite-0");
  });
});

describe("a revoked invite never comes back from the reuse cache (T69)", () => {
  it("makes a new invite for a retry after the old one was revoked", async () => {
    let refuse = true;
    const texts: string[] = [];
    const { flow, created } = harness({
      async sendMessage(accountId, text) {
        texts.push(text);
        if (refuse) throw { code: "packet_delivery_failed" };
        return response(accountId);
      },
    });
    choose(flow, AIKO);
    flow.start();
    await settle();
    flow.forgetInvite("invite-aaaa-1");
    refuse = false;
    flow.retry(AIKO.accountId);
    await settle();
    expect(created).toEqual([AIKO.accountId, AIKO.accountId]);
    expect(texts).toEqual(["yapinvite1:aaaa-1", "yapinvite1:aaaa-2"]);
  });

  it("does not send, or keep, an invite revoked while its answer was still on its way", async () => {
    const gates: (() => void)[] = [];
    let made = 0;
    const { flow, sent } = harness({
      async createInvite(accountId) {
        made += 1;
        const n = made;
        if (n === 1) await new Promise<void>((resolve) => gates.push(resolve));
        return {
          ok: true,
          linkText: `yapinvite1:${accountId.slice(0, 4)}-${n}`,
          inviteOperationId: `invite-${n}`,
        };
      },
    });
    choose(flow, AIKO);
    flow.start();
    await settle();
    flow.forgetInvite("invite-1");
    gates[0]?.();
    await settle();
    expect(statusOf(flow, AIKO)).toEqual({ kind: "failed", errorCode: INVITE_REVOKED_CODE, retryable: true });
    expect(sent).toEqual([]);
    flow.retry(AIKO.accountId);
    await settle();
    expect(made).toBe(2);
    expect(sent.map((message) => message.text)).toEqual(["yapinvite1:aaaa-2"]);
  });
});
