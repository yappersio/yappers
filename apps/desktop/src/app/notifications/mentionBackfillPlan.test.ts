import { expect, it, vi } from "vitest";
import { MentionBackfillPlan } from "./mentionBackfillPlan";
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
it("live events own count increases, missing live events requeue, and full resets are bounded", () => {
  const plan = new MentionBackfillPlan();
  const row = { key: "s/c", unread: 1, liveVersion: 0 };
  expect(plan.pass([row]).backfill).toEqual([row.key]);
  expect(plan.pass([{ ...row, unread: 2, pending: true }]).backfill).toEqual([]);
  expect(plan.pass([{ ...row, unread: 2, liveVersion: 1 }])).toEqual({ backfill: [], markers: [] });
  expect(plan.pass([{ ...row, unread: 3, liveVersion: 1 }]).backfill).toEqual([row.key]);
  expect(plan.pass([{ ...row, unread: 0, liveVersion: 1 }]).markers).toEqual([row.key]);
  plan.reset();
  const pass = plan.pass(Array.from({ length: 30 }, (_, i) => ({ ...row, key: `s/${i}` })));
  expect(new Set([...pass.backfill, ...pass.markers]).size).toBe(10);
});
