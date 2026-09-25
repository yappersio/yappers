import { describe, expect, it } from "vitest";

import { GROUP_WINDOW_MS, groupMessages, localDayKey, type GroupingAccessors } from "./messageGrouping";

interface Message {
  id: string;
  author: string;
  at: number;
}

const DAY = Date.UTC(2026, 8, 25, 10, 0, 0);
const minute = 60_000;

const accessors: GroupingAccessors<Message> = {
  keyOf: (message) => message.id,
  authorOf: (message) => message.author,
  timeOf: (message) => message.at,
  dayOf: (time) => new Date(time).toISOString().slice(0, 10),
};

function message(id: string, author: string, offsetMinutes: number): Message {
  return { id, author, at: DAY + offsetMinutes * minute };
}

describe("groupMessages", () => {
  it("groups consecutive messages by one author within five minutes of the first", () => {
    const groups = groupMessages(
      [message("a", "ada", 0), message("b", "ada", 2), message("c", "ada", 5), message("d", "ada", 6)],
      accessors,
    );
    expect(groups.map((group) => group.messages.map((item) => item.id))).toEqual([["a", "b", "c"], ["d"]]);
  });

  it("keys a group by its first message, so appends keep the key", () => {
    const before = groupMessages([message("a", "ada", 0)], accessors);
    const after = groupMessages([message("a", "ada", 0), message("b", "ada", 1)], accessors);
    expect(after[0].key).toBe(before[0].key);
    expect(after[0].startedAtMs).toBe(DAY);
  });

  it("breaks on another author", () => {
    const groups = groupMessages([message("a", "ada", 0), message("b", "bo", 1), message("c", "ada", 2)], accessors);
    expect(groups.map((group) => group.author)).toEqual(["ada", "bo", "ada"]);
  });

  it("breaks at a day boundary", () => {
    const late = { id: "a", author: "ada", at: Date.UTC(2026, 8, 25, 23, 58) };
    const early = { id: "b", author: "ada", at: Date.UTC(2026, 8, 26, 0, 1) };
    expect(early.at - late.at).toBeLessThan(GROUP_WINDOW_MS);
    expect(groupMessages([late, early], accessors)).toHaveLength(2);
  });

  it("breaks where the owner asks (the new-messages divider)", () => {
    const groups = groupMessages([message("a", "ada", 0), message("b", "ada", 1)], {
      ...accessors,
      breakBefore: (item) => item.id === "b",
    });
    expect(groups).toHaveLength(2);
  });

  it("never joins a message that is older than the group's start", () => {
    const groups = groupMessages([message("a", "ada", 3), message("b", "ada", 1)], accessors);
    expect(groups).toHaveLength(2);
  });

  it("returns no groups for no messages", () => {
    expect(groupMessages([], accessors)).toEqual([]);
  });
});

describe("localDayKey", () => {
  it("formats the local calendar day", () => {
    const time = new Date(2026, 0, 5, 12, 0).getTime();
    expect(localDayKey(time)).toBe("2026-01-05");
  });
});
