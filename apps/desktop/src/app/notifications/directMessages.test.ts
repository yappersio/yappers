import { describe, expect, it } from "vitest";

import { detectNewDirectMessages } from "./directMessages";
import { directMessage } from "./notificationFixtures";

const STARTED = 10_000;

function incoming(seq: number, admittedAtMs = STARTED + 1, createdAtMs = 1_000_000) {
  return directMessage({ archiveSeq: String(seq), admittedAtMs, createdAtMs });
}

function outgoing(seq: number) {
  return directMessage({ archiveSeq: String(seq), direction: "outgoing", admittedAtMs: STARTED + 1 });
}

function detect(
  messages: ReturnType<typeof incoming>[],
  seen: string | undefined,
  readThroughSeq: string | null = null,
  readThroughCreatedAtMs: number | null = null,
) {
  return detectNewDirectMessages({ seen, messages, readThroughSeq, readThroughCreatedAtMs, startedAtMs: STARTED });
}

describe("the first time a conversation is seen", () => {
  it("takes the friend's messages admitted on this device after the run started", () => {
    const fresh = incoming(7);
    expect(detect([fresh], undefined).fresh).toEqual([fresh]);
  });

  it("leaves out earlier ones: the backlog of a run before, or the mailbox at start", () => {
    const early = incoming(3, STARTED - 1);
    const late = incoming(4);
    expect(detect([late, early], undefined).fresh).toEqual([late]);
    expect(detect([early], undefined).fresh).toEqual([]);
  });

  it("takes a message admitted at the very start", () => {
    const atStart = incoming(9, STARTED);
    expect(detect([atStart], undefined).fresh).toEqual([atStart]);
  });

  it("leaves out the reader's own messages, from any device", () => {
    expect(detect([outgoing(8)], undefined).fresh).toEqual([]);
  });

  it("leaves out what the read mark covers", () => {
    const read = incoming(5);
    const unread = incoming(6);
    expect(detect([unread, read], undefined, "5").fresh).toEqual([unread]);
    expect(detect([unread], undefined, "6").fresh).toEqual([]);
  });

  it("compares sequences as numbers, not as text", () => {
    const ten = incoming(10);
    expect(detect([ten], undefined, "9").fresh).toEqual([ten]);
    expect(detect([incoming(9)], undefined, "10").fresh).toEqual([]);
  });

  it("remembers the newest sequence of either direction", () => {
    expect(detect([outgoing(12), incoming(11)], undefined).seen).toBe("12");
    expect(detect([], undefined).seen).toBeUndefined();
  });
});

describe("a conversation seen before", () => {
  it("takes the read mark as given: a loaded outgoing copy of old history reads nothing", () => {
    const older = incoming(11);
    const copiedHistory = outgoing(12);
    const future = incoming(13);
    expect(detect([future, copiedHistory, older], "10", "10").fresh).toEqual([future, older]);
    expect(detect([future, copiedHistory, older], "10", "12").fresh).toEqual([future]);
    expect(detect([future, copiedHistory, older], "10", "14").fresh).toEqual([]);
  });

  it("leaves out what another device read by creation time, whatever the sequence", () => {
    const readElsewhere = incoming(11, STARTED + 1, 2_000);
    const unread = incoming(12, STARTED + 1, 3_000);
    expect(detect([unread, readElsewhere], "10", null, 2_000).fresh).toEqual([unread]);
    expect(detect([unread, readElsewhere], "10", null, 3_000).fresh).toEqual([]);
  });
  it("takes the messages past the newest sequence it looked at, newest first", () => {
    const eleven = incoming(11);
    const twelve = incoming(12);
    const ten = incoming(10);
    const result = detect([twelve, eleven, ten], "10");
    expect(result.fresh).toEqual([twelve, eleven]);
    expect(result.seen).toBe("12");
  });

  it("does not need the admission time: a message is new by its sequence", () => {
    const late = incoming(20, STARTED - 5_000);
    expect(detect([late], "19").fresh).toEqual([late]);
  });

  it("takes a message once", () => {
    const twelve = incoming(12);
    const first = detect([twelve], "11");
    expect(first.fresh).toEqual([twelve]);
    expect(detect([twelve], first.seen).fresh).toEqual([]);
  });

  it("still leaves out the reader's own messages and the read ones", () => {
    const mine = outgoing(13);
    const read = incoming(14);
    const result = detect([read, mine], "12", "14");
    expect(result.fresh).toEqual([]);
    expect(result.seen).toBe("14");
  });

  it("never moves the newest sequence back", () => {
    expect(detect([incoming(5)], "9").seen).toBe("9");
  });
});
