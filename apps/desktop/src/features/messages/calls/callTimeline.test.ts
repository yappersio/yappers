import { describe, expect, it } from "vitest";

import type { DmCallLogEntry, DmCallOutcome } from "../../../bridge/dmCallsBridge";
import type { DirectMessageGroup } from "../messagesTimelineAdapter";

import { isCallLineGroup, mergeCallLines } from "./callTimeline";

const PEER = "a".repeat(64);

function group(key: string, startedAtMs: number): DirectMessageGroup {
  return { key, own: false, startedAtMs, messages: [] };
}

function call(
  id: string,
  endedAtMs: number,
  outcome: DmCallOutcome = "completed",
): DmCallLogEntry {
  return {
    callId: id.repeat(32).slice(0, 32),
    peerAccountId: PEER,
    video: false,
    direction: "incoming",
    outcome,
    startedAtMs: endedAtMs - 5_000,
    connectedAtMs: null,
    endedAtMs,
    durationMs: 0,
  };
}

/** The keys of a merged timeline, in order. */
function keys(groups: readonly { key: string }[]): string[] {
  return groups.map((entry) => entry.key);
}

describe("mergeCallLines", () => {
  const groups = [group("m1", 1_000), group("m2", 5_000), group("m3", 9_000)];

  it("hands the message groups back untouched when there are no calls", () => {
    expect(mergeCallLines(groups, [], false)).toBe(groups);
  });

  it("places each call before the first group that started after it ended", () => {
    const merged = mergeCallLines(
      groups,
      [call("a", 3_000), call("b", 7_000), call("c", 12_000)],
      false,
    );
    expect(keys(merged)).toEqual([
      "m1",
      `call:${"a".repeat(32)}`,
      "m2",
      `call:${"b".repeat(32)}`,
      "m3",
      `call:${"c".repeat(32)}`,
    ]);
  });

  it("puts a call that ended before the first message above it, when nothing older is unloaded", () => {
    const merged = mergeCallLines(groups, [call("a", 200)], false);
    expect(keys(merged)[0]).toBe(`call:${"a".repeat(32)}`);
    expect(keys(merged).slice(1)).toEqual(["m1", "m2", "m3"]);
  });

  it("holds back the calls older than the oldest loaded message while older ones are unloaded", () => {
    const calls = [call("a", 200), call("b", 3_000)];
    expect(keys(mergeCallLines(groups, calls, true))).toEqual([
      "m1",
      `call:${"b".repeat(32)}`,
      "m2",
      "m3",
    ]);
    // Once the oldest page is loaded, the older call joins.
    expect(keys(mergeCallLines(groups, calls, false))).toHaveLength(5);
  });

  it("shows no call above a history it has not reached at all", () => {
    expect(keys(mergeCallLines([], [call("a", 3_000)], true))).toEqual([]);
    expect(keys(mergeCallLines([], [call("a", 3_000)], false))).toEqual([`call:${"a".repeat(32)}`]);
  });

  it("puts a call that ended as a group started before that group", () => {
    const merged = mergeCallLines(groups, [call("a", 5_000)], false);
    expect(keys(merged)).toEqual(["m1", `call:${"a".repeat(32)}`, "m2", "m3"]);
  });

  it("makes a line of a call: keyed by its id, placed and dated by when it ended", () => {
    const merged = mergeCallLines(groups, [call("a", 3_000, "missed")], false);
    const line = merged[1];
    if (!isCallLineGroup(line)) throw new Error("the second group should be the call's line");
    expect(line.key).toBe(`call:${"a".repeat(32)}`);
    expect(line.startedAtMs).toBe(3_000);
    expect(line.call.outcome).toBe("missed");
    expect(isCallLineGroup(merged[0])).toBe(false);
  });

  it("keeps a line's object while its entry stays, so the timeline skips it", () => {
    const entry = call("a", 3_000);
    const first = mergeCallLines(groups, [entry], false)[1];
    const second = mergeCallLines([...groups, group("m4", 20_000)], [entry], false)[1];
    expect(second).toBe(first);
  });
});
