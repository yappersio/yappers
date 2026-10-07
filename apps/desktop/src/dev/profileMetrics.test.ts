import { describe, expect, it } from "vitest";
import { createProfileMetrics, PROFILE_EVENT_LIMIT, type RenderSample } from "./profileMetrics";

const sample = (id = "desktop", duration = 2): RenderSample => ({ id, phase: "update",
  actualDuration: duration, baseDuration: 8, startTime: 10, commitTime: 12 });

describe("preview numeric profile metrics", () => {
  it("aggregates commits and durations without retaining render objects", () => {
    const metrics = createProfileMetrics();
    metrics.record({ ...sample(), phase: "mount" });
    metrics.record(sample("desktop", 3));
    expect(metrics.read().scopes.desktop).toEqual({
      commits: 2, mounts: 1, actualMs: 5, baseMs: 16, maxActualMs: 3,
    });
  });
  it("bounds event history while keeping full numeric totals", () => {
    const metrics = createProfileMetrics();
    for (let index = 0; index < 1000; index += 1) metrics.record(sample());
    expect(metrics.read().events).toHaveLength(PROFILE_EVENT_LIMIT);
    expect(metrics.read().scopes.desktop.commits).toBe(1000);
    expect(metrics.read().dropped).toBe(1000 - PROFILE_EVENT_LIMIT);
  });
  it("bounds scope ids and ignores invalid durations", () => {
    const metrics = createProfileMetrics();
    metrics.record(sample("invalid", NaN));
    for (let index = 0; index < 20; index += 1) metrics.record(sample(`scope-${index}`));
    expect(Object.keys(metrics.read().scopes)).toHaveLength(16);
    expect(metrics.read().scopes.invalid).toBeUndefined();
  });
  it("returns detached snapshots and resets only collected counters", () => {
    const metrics = createProfileMetrics();
    metrics.record(sample());
    const snapshot = metrics.read();
    snapshot.scopes.desktop.commits = 500;
    snapshot.events[0].actualDuration = 500;
    expect(metrics.read().scopes.desktop.commits).toBe(1);
    expect(metrics.read().events[0].actualDuration).toBe(2);
    metrics.reset();
    expect(metrics.read()).toEqual({ version: 1, dropped: 0, scopes: {}, events: [] });
  });
});
