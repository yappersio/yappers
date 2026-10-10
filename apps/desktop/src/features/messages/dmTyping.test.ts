import { describe, expect, it, vi } from "vitest";

import type { DmTypingChanged, DmTypingOutcome } from "../../bridge/dmTypingBridge";

import {
  DM_TYPING_RETRY_MS,
  DM_TYPING_SIGNAL_INTERVAL_MS,
  NO_DM_TYPING,
  createDmTypingSender,
  isDmPeerTyping,
  reduceDmTyping,
  type DmTypingState,
} from "./dmTyping";

const ACCOUNT = "a".repeat(64);
const PEER = "b".repeat(64);
const OTHER_PEER = "c".repeat(64);

function sender(outcome: DmTypingOutcome | (() => DmTypingOutcome) = "written") {
  let clock = 1_000;
  const sent: boolean[] = [];
  const send = vi.fn(async (typing: boolean) => {
    sent.push(typing);
    return typeof outcome === "function" ? outcome() : outcome;
  });
  const typing = createDmTypingSender({ send, now: () => clock });
  typing.setEnabled(true);
  return {
    typing,
    sent,
    advance(milliseconds: number) {
      clock += milliseconds;
    },
    settle: () => new Promise<void>((resolve) => setTimeout(resolve, 0)),
  };
}

describe("a DM composer's typing signals", () => {
  it("signals nothing until typing indicators are on", async () => {
    const { typing, sent, settle } = sender();
    typing.setEnabled(false);
    typing.input("hello");
    await settle();
    expect(sent).toEqual([]);
  });

  it("signals the first input, then at most every four seconds while the user keeps typing", async () => {
    const { typing, sent, advance, settle } = sender();
    typing.input("h");
    typing.input("he");
    await settle();
    expect(sent).toEqual([true]);
    advance(DM_TYPING_SIGNAL_INTERVAL_MS - 1);
    typing.input("hel");
    await settle();
    expect(sent).toEqual([true]);
    advance(1);
    typing.input("hell");
    await settle();
    expect(sent).toEqual([true, true]);
  });

  it("repeats a start no more often than the backend writes one (three seconds)", () => {
    expect(DM_TYPING_SIGNAL_INTERVAL_MS).toBeGreaterThan(3_000);
    expect(DM_TYPING_SIGNAL_INTERVAL_MS).toBeLessThan(6_000);
  });

  it("ends the signal on a stop, once, and on a cleared box", async () => {
    const { typing, sent, settle } = sender();
    typing.stop();
    await settle();
    expect(sent).toEqual([]);
    typing.input("hello");
    typing.stop();
    typing.stop();
    await settle();
    expect(sent).toEqual([true, false]);
    typing.input("again");
    typing.input("   ");
    await settle();
    expect(sent).toEqual([true, false, true, false]);
  });

  it("ends a running signal when typing indicators are turned off", async () => {
    const { typing, sent, settle } = sender();
    typing.input("hello");
    typing.setEnabled(false);
    typing.input("hello again");
    await settle();
    expect(sent).toEqual([true, false]);
  });

  it("asks again soon when the backend swallowed a start that came right after a stop", async () => {
    const answers: DmTypingOutcome[] = ["coalesced", "written"];
    const { typing, sent, advance, settle } = sender(() => answers.shift() ?? "written");
    typing.input("one");
    await settle();
    advance(DM_TYPING_RETRY_MS - 1);
    typing.input("one more");
    await settle();
    expect(sent).toEqual([true]);
    advance(1);
    typing.input("one more word");
    await settle();
    expect(sent).toEqual([true, true]);
  });

  it("keeps the usual interval after a start the backend wrote", async () => {
    const { typing, sent, advance, settle } = sender("written");
    typing.input("one");
    await settle();
    advance(DM_TYPING_RETRY_MS);
    typing.input("one more");
    await settle();
    expect(sent).toEqual([true]);
  });

  it("sends the calls one at a time, in order, so a stop never overtakes the signal it ends", async () => {
    const order: string[] = [];
    const releases: (() => void)[] = [];
    const typing = createDmTypingSender({
      send: (value) =>
        new Promise<DmTypingOutcome>((resolve) => {
          order.push(`start ${value}`);
          releases.push(() => {
            order.push(`end ${value}`);
            resolve("written");
          });
        }),
      now: () => 0,
    });
    typing.setEnabled(true);
    typing.input("hello");
    typing.stop();
    expect(order).toEqual(["start true"]);
    releases[0]!();
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    expect(order).toEqual(["start true", "end true", "start false"]);
  });

  it("never reports a failed signal, and the next input tries again", async () => {
    let fail = true;
    const send = vi.fn(async (_typing: boolean): Promise<DmTypingOutcome> => {
      if (fail) throw new Error("no network");
      return "written";
    });
    let clock = 0;
    const typing = createDmTypingSender({ send, now: () => clock });
    typing.setEnabled(true);
    typing.input("hello");
    await new Promise((resolve) => setTimeout(resolve, 0));
    fail = false;
    clock += DM_TYPING_SIGNAL_INTERVAL_MS;
    typing.input("hello again");
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(send).toHaveBeenCalledTimes(2);
  });
});

function event(overrides: Partial<DmTypingChanged> = {}): DmTypingChanged {
  return {
    accountId: ACCOUNT,
    sessionId: "1",
    networkGeneration: "1",
    typingGeneration: "1",
    peerAccountId: PEER,
    active: true,
    reset: false,
    ...overrides,
  };
}

function reset(overrides: Partial<DmTypingChanged> = {}): DmTypingChanged {
  return event({ peerAccountId: null, active: false, reset: true, ...overrides });
}

describe("who types in direct messages", () => {
  it("holds a friend while the backend says they type, and drops them when it says they stopped", () => {
    const typing = reduceDmTyping(NO_DM_TYPING, event());
    expect(isDmPeerTyping(typing, ACCOUNT, PEER)).toBe(true);
    expect(isDmPeerTyping(typing, ACCOUNT, OTHER_PEER)).toBe(false);
    const stopped = reduceDmTyping(typing, event({ active: false }));
    expect(isDmPeerTyping(stopped, ACCOUNT, PEER)).toBe(false);
  });

  it("holds several friends at once", () => {
    let state: DmTypingState = reduceDmTyping(NO_DM_TYPING, event());
    state = reduceDmTyping(state, event({ peerAccountId: OTHER_PEER }));
    expect(isDmPeerTyping(state, ACCOUNT, PEER)).toBe(true);
    expect(isDmPeerTyping(state, ACCOUNT, OTHER_PEER)).toBe(true);
    state = reduceDmTyping(state, event({ peerAccountId: PEER, active: false }));
    expect(isDmPeerTyping(state, ACCOUNT, PEER)).toBe(false);
    expect(isDmPeerTyping(state, ACCOUNT, OTHER_PEER)).toBe(true);
  });

  it("returns the same state for an event that changes nothing", () => {
    const typing = reduceDmTyping(NO_DM_TYPING, event());
    expect(reduceDmTyping(typing, event())).toBe(typing);
    const idle = reduceDmTyping(NO_DM_TYPING, event({ active: false }));
    expect(reduceDmTyping(idle, event({ active: false }))).toBe(idle);
    expect(reduceDmTyping(NO_DM_TYPING, reset({ accountId: null, typingGeneration: null }))).toBe(NO_DM_TYPING);
  });

  it("ends everyone on a reset", () => {
    const typing = reduceDmTyping(reduceDmTyping(NO_DM_TYPING, event()), event({ peerAccountId: OTHER_PEER }));
    const ended = reduceDmTyping(typing, reset());
    expect(isDmPeerTyping(ended, ACCOUNT, PEER)).toBe(false);
    expect(isDmPeerTyping(ended, ACCOUNT, OTHER_PEER)).toBe(false);
    // The friends who type next are of the binding the reset named.
    expect(isDmPeerTyping(reduceDmTyping(ended, event()), ACCOUNT, PEER)).toBe(true);
  });

  it("ends the typers of an old binding when the network, session or typing owner changes", () => {
    const typing = reduceDmTyping(NO_DM_TYPING, event());
    for (const change of [
      { networkGeneration: "2" },
      { sessionId: "2" },
      { typingGeneration: "2" },
    ]) {
      const moved = reduceDmTyping(typing, event({ ...change, peerAccountId: OTHER_PEER }));
      expect(isDmPeerTyping(moved, ACCOUNT, PEER)).toBe(false);
      expect(isDmPeerTyping(moved, ACCOUNT, OTHER_PEER)).toBe(true);
    }
  });

  it("shows nobody without an account or a running typing owner", () => {
    const typing = reduceDmTyping(NO_DM_TYPING, event());
    expect(reduceDmTyping(typing, reset({ accountId: null, typingGeneration: null }))).toBe(NO_DM_TYPING);
    expect(reduceDmTyping(typing, reset({ typingGeneration: null }))).toBe(NO_DM_TYPING);
  });

  it("shows a friend only to the account the binding is for", () => {
    const typing = reduceDmTyping(NO_DM_TYPING, event());
    expect(isDmPeerTyping(typing, "d".repeat(64), PEER)).toBe(false);
  });
});
