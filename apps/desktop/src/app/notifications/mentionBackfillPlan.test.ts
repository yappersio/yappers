import { expect, it, vi } from "vitest";
import type { ScopedQueryEntry } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { MentionBackfillPlan, backfillChannels } from "./mentionBackfillPlan";
import { channelSummary } from "./notificationFixtures";
it("forgets departed channels while retaining live catch-up baselines", () => {
  const plan = new MentionBackfillPlan();
  const a = { key: "s/a", unread: 1, liveVersion: 0 };
  const b = { ...a, key: "s/b" };
  plan.pass([a, b]);
  expect(plan.pass([b]).backfill).toEqual([]);
  expect(plan.pass([a, b]).backfill).toEqual([a.key]);
});
it("repeated list refetches do not repeat page or marker fetches", () => {
  const plan = new MentionBackfillPlan();
  const pages = vi.fn(),
    markers = vi.fn();
  for (let refetch = 0; refetch < 3; refetch++) {
    const pass = plan.pass(
      Array.from({ length: 10 }, (_, i) => ({ key: `space/${i}`, unread: 3, liveVersion: 0 })),
    );
    pass.backfill.forEach((key) => {
      pages(key);
      markers(key);
    });
  }
  expect(pages).toHaveBeenCalledTimes(10);
  expect(markers).toHaveBeenCalledTimes(10);
});
it("a channel list being refetched keeps its unread channels, so none is read again", () => {
  const plan = new MentionBackfillPlan();
  const list = (status: "ready" | "refreshing"): ScopedQueryEntry => ({
    kind: "channels", spaceId: "s", status, requestGeneration: 1, errorCode: null,
    categories: [], channels: [channelSummary({ channelId: "t", unreadCount: 2 })],
  });
  const look = () => ({ version: 0, pending: 0 });
  const read = (status: "ready" | "refreshing") =>
    plan.pass(backfillChannels([list(status)], new Set(["s/t"]), look));
  expect(read("ready")).toEqual({ backfill: ["s/t"], markers: ["s/t"] });
  expect(read("refreshing")).toEqual({ backfill: [], markers: [] });
  expect(read("ready")).toEqual({ backfill: [], markers: [] });
});
it("live events own increases, missing looks requeue and full resets stay bounded", () => {
  const plan = new MentionBackfillPlan();
  const row = { key: "s/c", unread: 1, liveVersion: 0, unresolved: true };
  expect(plan.pass([row]).backfill).toEqual([row.key]);
  expect(plan.pass([{ ...row, unread: 2, pending: true }]).backfill).toEqual([]);
  expect(plan.pass([{ ...row, unread: 2, liveVersion: 1 }])).toEqual({ backfill: [], markers: [] });
  expect(plan.pass([{ ...row, unread: 3, liveVersion: 1 }]).backfill).toEqual([row.key]);
  expect(plan.pass([{ ...row, unread: 0, liveVersion: 1 }]).markers).toEqual([row.key]);
  plan.reset();
  const pass = plan.pass(Array.from({ length: 30 }, (_, i) => ({ ...row, key: `s/${i}` })));
  expect(new Set([...pass.backfill, ...pass.markers]).size).toBe(10);
});

it("defers the five channels beyond the first ten instead of dropping them", () => {
  const plan = new MentionBackfillPlan();
  const channels = Array.from({ length: 15 }, (_, i) => ({
    key: `s/${i}`,
    unread: 1,
    liveVersion: 0,
  }));
  expect(plan.pass(channels).backfill).toEqual(channels.slice(0, 10).map((row) => row.key));
  expect(plan.deferred).toBe(true);
  expect(plan.pass(channels).backfill).toEqual(channels.slice(10).map((row) => row.key));
  expect(plan.deferred).toBe(false);
  expect(plan.pass(channels).backfill).toEqual([]);
});
it("filters marker candidates before capping and defers only admitted work", () => {
  const plan = new MentionBackfillPlan();
  const channels = Array.from({ length: 15 }, (_, i) => ({
    key: `s/${i}`,
    unread: 0,
    liveVersion: 0,
    unresolved: i === 10,
  }));
  expect(plan.pass(channels).markers).toEqual(["s/10"]);
  plan.reset();
  const pending = channels.map((row) => ({ ...row, unresolved: true }));
  expect(plan.pass(pending).markers).toHaveLength(10);
  expect(plan.pass(pending).markers).toEqual(pending.slice(10).map((row) => row.key));
});
