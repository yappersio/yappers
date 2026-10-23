import { describe, expect, it, vi } from "vitest";

import type { TargetedInviteRow, TargetedInvitesPage } from "../../bridge/scopedTargetedInvitesBridge";
import type { SpaceShortCode } from "../../bridge/shortCodesBridge";
import type { AppInvalidatedEvent } from "../../bridge/stateEvents";

import { createSentInvitesQuery, SENT_INVITE_PAGES_PER_READ } from "./sentInvitesQuery";

const binding = {
  accountId: "a".repeat(64),
  localDeviceId: "b".repeat(64),
  localDeviceGeneration: 1,
  spaceId: "c".repeat(64),
};

function row(n: number): TargetedInviteRow {
  return {
    inviteOperationId: n.toString(16).padStart(64, "0"),
    targetAccountId: "e".repeat(64),
    issuedAtMs: n,
    expiresAtMs: 10_000_000,
    lifecycle: "available",
    acceptedOperationId: null,
  };
}

function page(rows: TargetedInviteRow[], nextCursor: string | null = null): TargetedInvitesPage {
  return { ...binding, capturedAtMs: 1, rows, partial: nextCursor !== null, nextCursor };
}

const settle = async () => {
  for (let turn = 0; turn < 10; turn += 1) await Promise.resolve();
};

interface Pending<T> {
  resolve(value: T): void;
  reject(error: unknown): void;
}

function setup() {
  let authority: string | null = "A:device:1:Space:invite";
  const subscribers = new Set<() => void>();
  const events: ((event: AppInvalidatedEvent) => void)[] = [];
  const listeners: Pending<() => void>[] = [];
  const reads: (Pending<TargetedInvitesPage> & { cursor: string | null })[] = [];
  const codes: Pending<readonly SpaceShortCode[]>[] = [];
  const query = createSentInvitesQuery(binding, {
    authority: () => authority,
    subscribeAuthority(listener) {
      subscribers.add(listener);
      return () => {
        subscribers.delete(listener);
      };
    },
    listen(listener) {
      events.push(listener);
      return new Promise((resolve, reject) => listeners.push({ resolve, reject }));
    },
    read: (_binding, cursor) => new Promise((resolve, reject) => reads.push({ cursor, resolve, reject })),
    readCodes: () => new Promise((resolve, reject) => codes.push({ resolve, reject })),
  });
  const change = (value: string | null) => {
    authority = value;
    for (const listener of subscribers) listener();
  };
  const invalidate = (scope: AppInvalidatedEvent["scopes"][number], accountId: string | null = binding.accountId) => {
    events.at(-1)?.({ revision: 2, sessionId: 1, full: false, fullCause: null, accountId, scopes: [scope] });
  };
  const start = async () => {
    query.start();
    listeners.at(-1)?.resolve(vi.fn());
    await settle();
  };
  /** Answers the codes and then the pages, in order. */
  const answer = async (...pages: TargetedInvitesPage[]) => {
    codes.at(-1)?.resolve([]);
    await settle();
    for (const next of pages) {
      reads.at(-1)?.resolve(next);
      await settle();
    }
  };
  return { query, reads, codes, listeners, subscribers, change, invalidate, start, answer };
}

describe("the sent invites read", () => {
  it("listens before its first read, and drops a listener that arrives after it stopped", async () => {
    const f = setup();
    f.query.start();
    expect(f.codes).toHaveLength(0);
    f.query.stop();
    const stop = vi.fn();
    f.listeners[0]?.resolve(stop);
    await settle();
    expect(stop).toHaveBeenCalledOnce();
    expect(f.codes).toHaveLength(0);
    expect(f.subscribers.size).toBe(0);
  });

  it("follows the cursor past empty pages, up to its page budget, then waits to be asked", async () => {
    const f = setup();
    await f.start();
    const pages = Array.from({ length: SENT_INVITE_PAGES_PER_READ }, (_, index) =>
      page(index === 1 ? [row(1)] : [], `cursor-${index}`),
    );
    await f.answer(...pages);
    expect(f.reads.map((read) => read.cursor)).toEqual([null, "cursor-0", "cursor-1", "cursor-2"]);
    expect(f.query.getSnapshot()).toMatchObject({
      phase: "ready",
      partial: true,
      nextCursor: `cursor-${SENT_INVITE_PAGES_PER_READ - 1}`,
    });
    expect(f.query.getSnapshot().rows.map((item) => item.issuedAtMs)).toEqual([1]);
    f.query.more();
    expect(f.reads.at(-1)?.cursor).toBe(`cursor-${SENT_INVITE_PAGES_PER_READ - 1}`);
    f.reads.at(-1)?.resolve(page([row(2), row(1)]));
    await settle();
    expect(f.query.getSnapshot()).toMatchObject({ phase: "ready", partial: false, nextCursor: null });
    expect(f.query.getSnapshot().rows.map((item) => item.issuedAtMs)).toEqual([1, 2]);
    f.query.stop();
  });

  it("refuses a cursor that does not move", async () => {
    const f = setup();
    await f.start();
    await f.answer(page([], "same"), page([], "same"));
    expect(f.query.getSnapshot().phase).toBe("error");
    f.query.stop();
  });

  it.each(["success", "error"])("never shows an old %s after the reader's authority changed", async (kind) => {
    const f = setup();
    await f.start();
    f.codes[0]?.resolve([]);
    await settle();
    f.change(null);
    expect(f.query.getSnapshot()).toMatchObject({ phase: "unavailable", rows: [] });
    f.change("A:device:1:Space:invite");
    if (kind === "success") f.reads[0]?.resolve(page([row(1)]));
    else f.reads[0]?.reject({ code: "scoped_rejected" });
    await settle();
    expect(f.query.getSnapshot()).toMatchObject({ phase: "loading", rows: [], errorCode: null });
    await f.answer(page([row(2)]));
    expect(f.query.getSnapshot().rows.map((item) => item.issuedAtMs)).toEqual([2]);
    f.query.stop();
  });

  it.each(["account", "spaceList", "space"] as const)(
    "keeps its rows on screen on a %s invalidation until the new answer replaces them (R3-07)",
    async (kind) => {
      const f = setup();
      await f.start();
      await f.answer(page([row(1)]));
      f.invalidate(kind === "space" ? { kind, spaceId: binding.spaceId } : { kind });
      expect(f.query.getSnapshot()).toMatchObject({ phase: "ready", pending: true });
      expect(f.query.getSnapshot().rows.map((item) => item.issuedAtMs)).toEqual([1]);
      expect(f.codes).toHaveLength(2);
      await f.answer(page([row(2)]));
      expect(f.query.getSnapshot()).toMatchObject({ phase: "ready", pending: false });
      expect(f.query.getSnapshot().rows.map((item) => item.issuedAtMs)).toEqual([2]);
      f.query.stop();
    },
  );

  it("coalesces a burst of Space events into the running read and one rerun (R3-07)", async () => {
    const f = setup();
    await f.start();
    await f.answer(page([row(1)]));
    for (let index = 0; index < 20; index += 1) {
      f.invalidate({ kind: "space", spaceId: binding.spaceId });
    }
    expect(f.codes).toHaveLength(2);
    await f.answer(page([row(2)]));
    expect(f.codes).toHaveLength(3);
    await f.answer(page([row(3)]));
    expect(f.codes).toHaveLength(3);
    expect(f.query.getSnapshot().rows.map((item) => item.issuedAtMs)).toEqual([3]);
    f.query.stop();
  });

  it("refreshes the whole span already read, not only the first pages (R3-07)", async () => {
    const f = setup();
    await f.start();
    const span = SENT_INVITE_PAGES_PER_READ + 1;
    const first = Array.from({ length: SENT_INVITE_PAGES_PER_READ }, (_, index) =>
      page([row(index)], `c${index}`),
    );
    await f.answer(...first);
    f.query.more();
    f.reads.at(-1)?.resolve(page([row(9)]));
    await settle();
    const before = f.reads.length;
    f.invalidate({ kind: "space", spaceId: binding.spaceId });
    const again = Array.from({ length: span }, (_, index) => page([row(index)], `c${index}`));
    await f.answer(...again);
    expect(f.reads.slice(before).map((read) => read.cursor)).toEqual([
      null,
      ...Array.from({ length: span - 1 }, (_, index) => `c${index}`),
    ]);
    expect(f.query.getSnapshot().rows).toHaveLength(span);
    f.query.stop();
  });

  it("ignores another account's or another Space's invalidation", async () => {
    const f = setup();
    await f.start();
    await f.answer(page([row(1)]));
    f.invalidate({ kind: "space", spaceId: binding.spaceId }, "f".repeat(64));
    f.invalidate({ kind: "space", spaceId: "d".repeat(64) });
    f.invalidate({ kind: "spaceChannel", spaceId: binding.spaceId, channelId: "d".repeat(64) });
    expect(f.query.getSnapshot().rows).toHaveLength(1);
    expect(f.codes).toHaveLength(1);
    f.query.stop();
  });

  it("reruns once after a refresh that came during a read, as after a revoke", async () => {
    const f = setup();
    await f.start();
    f.codes[0]?.resolve([]);
    await settle();
    f.query.refresh();
    f.reads[0]?.resolve(page([row(1)]));
    await settle();
    expect(f.query.getSnapshot().rows.map((item) => item.issuedAtMs)).toEqual([1]);
    expect(f.codes).toHaveLength(2);
    await f.answer(page([row(2)]));
    expect(f.query.getSnapshot().rows.map((item) => item.issuedAtMs)).toEqual([2]);
    f.query.stop();
  });

  it("shows no rows for a failed read", async () => {
    const f = setup();
    await f.start();
    f.codes[0]?.reject({ code: "scoped_network_unavailable" });
    await settle();
    expect(f.query.getSnapshot()).toMatchObject({
      phase: "error",
      rows: [],
      errorCode: "scoped_network_unavailable",
    });
    f.query.stop();
  });
});
