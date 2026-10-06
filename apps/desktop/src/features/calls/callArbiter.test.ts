import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { DmCall, DmCallState } from "../../bridge/dmCallsBridge";
import type { ScopedVoiceState } from "../../bridge/scopedVoiceBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import type { ConfirmRequest, ConfirmResult } from "../../shared/ui/overlay/confirmQueue";
import { IDLE_DM_CALL_STATE } from "../messages/calls/dmCallModel";

import {
  CALL_END_TIMEOUT_MS,
  callQuestion,
  createCallArbiter,
  planCall as planWithShare,
  type CallIntent,
  type CallSlot,
  type DmSide,
  type ShareSide,
  type VoiceSide,
} from "./callArbiter";

const SPACE = "1".repeat(64);
const LOUNGE = "2".repeat(64);
const STAGE = "3".repeat(64);
const AIKO = "a".repeat(64);
const KENJI = "b".repeat(64);
const CALL_ID = "c".repeat(32);

const NAMES: Record<string, string> = { [AIKO]: "Aiko", [KENJI]: "Kenji" };
const CHANNELS: Record<string, string> = { [LOUNGE]: "Lounge", [STAGE]: "Stage" };

/** A voice state as far as the arbiter reads it: the channel, and no more. */
function voiceIn(channelId: string | null): ScopedVoiceState {
  return {
    channel:
      channelId === null ? null : { spaceId: SPACE, channelId, muted: false, deafened: false },
    mediaActive: channelId !== null,
    mediaError: null,
    call: { forwarded: false, relayingFor: 0, notice: null },
  } as ScopedVoiceState;
}

function callState(overrides: Partial<DmCall> | null): DmCallState {
  if (overrides === null) return IDLE_DM_CALL_STATE;
  return {
    ...IDLE_DM_CALL_STATE,
    call: {
      callId: CALL_ID,
      peerAccountId: AIKO,
      direction: "outgoing",
      phase: "ringing",
      startedAtMs: 1_000,
      connectedAtMs: null,
      peerRinging: false,
      ...overrides,
    },
  };
}

const RING = { direction: "incoming", phase: "ringing" } as const;
const CALLING = { direction: "outgoing", phase: "ringing", peerRinging: false } as const;
const RINGING = { direction: "outgoing", phase: "ringing", peerRinging: true } as const;
const CONNECTING = { direction: "incoming", phase: "connecting" } as const;
const IN_CALL = { direction: "outgoing", phase: "in_call", connectedAtMs: 2_000 } as const;

/** No screen share: nothing to stop, no picker open. */
const NO_SHARE: ShareSide = {
  sharing: () => false,
  picking: () => false,
  subscribe: () => () => {},
  stop: async () => {},
};

/** `planWithShare` for a device that shares nothing. */
const planCall = (
  intent: CallIntent,
  voice: ScopedVoiceState | null,
  dm: DmCallState,
  sharing = false,
) => planWithShare(intent, voice, dm, sharing);

/** What the person answers the shared confirm with. */
type Answer = "confirm" | "cancel";

/**
 * The two call sides and the arbiter's outputs, all in memory: the order in which the calls were
 * ended and the action ran, every question asked, every notice told.
 */
function harness(options: {
  voice?: ScopedVoiceState | null;
  dm?: DmCallState;
  answer?: Answer;
  /** Runs once the question is open, before the person answers (calls change under it). */
  whileAsking?: () => void;
  /** The DM call ends this long after the hang-up answered; 0 ends it with the answer. */
  endsAfterMs?: number;
  voicePending?: boolean;
  hangUpFails?: boolean;
  /** This device shares its screen (`"live"`), or its source picker is open (`"picking"`). */
  share?: "live" | "picking";
  /** The share does not stop when asked to. */
  shareStays?: boolean;
  /** Whether the host closes a question whose target went stale, as the confirm host does. */
  hostChecksTarget?: boolean;
} = {}) {
  let voice = options.voice ?? voiceIn(null);
  let dm = options.dm ?? IDLE_DM_CALL_STATE;
  let voicePending = options.voicePending ?? false;
  let share = options.share ?? null;
  const listeners = new Set<() => void>();
  const changed = () => [...listeners].forEach((listener) => listener());
  const order: string[] = [];
  const questions: ConfirmRequest<unknown>[] = [];
  const dialogMessages: string[] = [];
  const notices: { tone: string; title: string }[] = [];
  const subscribe = (listener: () => void) => {
    listeners.add(listener);
    return () => listeners.delete(listener);
  };

  const voiceSide: VoiceSide = {
    read: () => voice,
    busy: () => voicePending,
    subscribe,
    async leave() {
      order.push("leave");
      voice = voiceIn(null);
      changed();
      return true;
    },
  };
  const dmSide: DmSide = {
    read: () => dm,
    subscribe,
    async hangUp() {
      order.push("hangUp");
      if (options.hangUpFails === true) throw { code: "dm_call_unavailable" };
      const end = () => {
        dm = IDLE_DM_CALL_STATE;
        changed();
      };
      if ((options.endsAfterMs ?? 0) === 0) end();
      else setTimeout(end, options.endsAfterMs);
    },
  };
  const shareSide: ShareSide = {
    sharing: () => share === "live",
    picking: () => share === "picking",
    subscribe,
    async stop() {
      order.push("stopShare");
      if (options.shareStays === true) return;
      share = null;
      changed();
    },
  };
  const arbiter = createCallArbiter({
    dm: dmSide,
    share: shareSide,
    names: { peer: (id) => NAMES[id] ?? id, channel: (_space, id) => CHANNELS[id] ?? null },
    messages: () => enCatalog,
    notify: (notice) => notices.push(notice),
    async confirm<R>(request: ConfirmRequest<R>): Promise<ConfirmResult<R>> {
      questions.push(request as ConfirmRequest<unknown>);
      options.whileAsking?.();
      if ((options.answer ?? "confirm") === "cancel") return { status: "cancelled" };
      if (
        (options.hostChecksTarget ?? true) &&
        request.target !== undefined &&
        !request.target.isCurrent()
      ) {
        return { status: "invalidated" };
      }
      const result = await request.action?.(new AbortController().signal);
      if (result === undefined || result.ok) return { status: "confirmed", value: result?.value };
      dialogMessages.push(result.message);
      return { status: "cancelled" };
    },
  });

  return {
    arbiter,
    voiceSide,
    order,
    questions,
    dialogMessages,
    notices,
    setVoice(next: ScopedVoiceState) {
      voice = next;
      changed();
    },
    setDm(next: DmCallState) {
      dm = next;
      changed();
    },
    setVoicePending(next: boolean) {
      voicePending = next;
      changed();
    },
    setShare(next: "live" | "picking" | null) {
      share = next;
      changed();
    },
    /** Runs `intent` with an action that records itself and answers `"acted"`. */
    run(intent: CallIntent) {
      return arbiter.run(intent, voiceSide, async () => {
        order.push("act");
        return "acted";
      });
    },
  };
}

const JOIN_STAGE: CallIntent = { kind: "joinVoice", spaceId: SPACE, channelId: STAGE };
const CALL_AIKO: CallIntent = { kind: "startDm", peerAccountId: AIKO };
const CALL_KENJI: CallIntent = { kind: "startDm", peerAccountId: KENJI };
const ACCEPT: CallIntent = { kind: "acceptDm", callId: CALL_ID };

afterEach(() => {
  vi.useRealTimers();
});

describe("captured owner during arbitration", () => {
  it("does not end the source call or act after ownership changes in confirmation", async () => {
    let current = true;
    const h = harness({ dm: callState(IN_CALL), whileAsking: () => { current = false; } });
    const act = vi.fn(async () => "new call");
    expect(await h.arbiter.run(CALL_KENJI, h.voiceSide, act, () => current)).toEqual({ status: "cancelled" });
    expect(h.order).toEqual([]); expect(act).not.toHaveBeenCalled();
  });
  it("rechecks ownership after waiting for a source voice command, before leaving it", async () => {
    let current = true;
    const h = harness({ voice: voiceIn(LOUNGE), dm: callState(RING), voicePending: true });
    const act = vi.fn(async () => "new call");
    const running = h.arbiter.run(ACCEPT, h.voiceSide, act, () => current);
    current = false; h.setVoicePending(false);
    expect(await running).toEqual({ status: "cancelled" });
    expect(h.order).toEqual([]); expect(act).not.toHaveBeenCalled(); expect(h.notices).toEqual([]);
  });
});

describe("planCall: what an intent finds in the way", () => {
  const voice = voiceIn(LOUNGE);

  it("moves between voice channels at once, and treats the same channel as already there", () => {
    expect(planCall(JOIN_STAGE, voice, IDLE_DM_CALL_STATE)).toEqual({ kind: "go" });
    expect(planCall({ ...JOIN_STAGE, channelId: LOUNGE }, voice, IDLE_DM_CALL_STATE)).toEqual({
      kind: "same",
    });
    expect(planCall(JOIN_STAGE, voiceIn(null), IDLE_DM_CALL_STATE)).toEqual({ kind: "go" });
    expect(planCall(JOIN_STAGE, null, IDLE_DM_CALL_STATE)).toEqual({ kind: "go" });
  });

  it("asks before a DM call in any phase is ended for a voice join", () => {
    for (const phase of [CALLING, RINGING, CONNECTING, IN_CALL]) {
      const plan = planCall(JOIN_STAGE, voiceIn(null), callState(phase));
      expect(plan.kind).toBe("ask");
    }
  });

  it("lets a ring go on ringing while a voice channel is joined", () => {
    expect(planCall(JOIN_STAGE, voiceIn(null), callState(RING))).toEqual({ kind: "go" });
    expect(planCall(JOIN_STAGE, voice, callState(RING))).toEqual({ kind: "go" });
  });

  it("asks to leave the channel, end the call or decline the ring before calling", () => {
    expect(planCall(CALL_KENJI, voice, IDLE_DM_CALL_STATE)).toEqual({
      kind: "ask",
      ends: [{ kind: "voice", spaceId: SPACE, channelId: LOUNGE }],
    });
    expect(planCall(CALL_KENJI, voiceIn(null), callState(IN_CALL))).toEqual({
      kind: "ask",
      ends: [{ kind: "dm", callId: CALL_ID, peerAccountId: AIKO, ringingOut: false }],
    });
    expect(planCall(CALL_KENJI, voiceIn(null), callState(CALLING))).toEqual({
      kind: "ask",
      ends: [{ kind: "dm", callId: CALL_ID, peerAccountId: AIKO, ringingOut: true }],
    });
    expect(planCall(CALL_KENJI, voiceIn(null), callState(RING))).toEqual({
      kind: "ask",
      ends: [{ kind: "ring", callId: CALL_ID, peerAccountId: AIKO }],
    });
    expect(planCall(CALL_KENJI, voice, callState(RING))).toEqual({
      kind: "ask",
      ends: [
        { kind: "voice", spaceId: SPACE, channelId: LOUNGE },
        { kind: "ring", callId: CALL_ID, peerAccountId: AIKO },
      ],
    });
  });

  it("calls a friend the device is already calling, or that is calling, no second time", () => {
    for (const phase of [CALLING, RINGING, CONNECTING, IN_CALL, RING]) {
      expect(planCall(CALL_AIKO, voiceIn(null), callState(phase))).toEqual({ kind: "same" });
    }
  });

  it("leaves the voice channel to accept a ring, and finds a ring that is gone", () => {
    expect(planCall(ACCEPT, voice, callState(RING))).toEqual({
      kind: "end",
      ends: [{ kind: "voice", spaceId: SPACE, channelId: LOUNGE }],
    });
    expect(planCall(ACCEPT, voiceIn(null), callState(RING))).toEqual({ kind: "go" });
    expect(planCall(ACCEPT, voice, IDLE_DM_CALL_STATE)).toEqual({ kind: "gone" });
    expect(planCall({ kind: "acceptDm", callId: "d".repeat(32) }, voice, callState(RING))).toEqual({
      kind: "gone",
    });
    // A call that already runs is not a ring to accept.
    expect(planCall(ACCEPT, voiceIn(null), callState(IN_CALL))).toEqual({ kind: "gone" });
  });
});

describe("the question the confirm asks", () => {
  const text = enCatalog.calls;
  const names = { peer: (id: string) => NAMES[id] ?? id, channel: () => "Lounge" };
  const ask = (intent: CallIntent, ends: CallSlot[]) => callQuestion(text, intent, ends, names);

  it("names the channel that is left and the friend that is called", () => {
    const question = ask(CALL_KENJI, [{ kind: "voice", spaceId: SPACE, channelId: LOUNGE }]);
    expect(question.title).toBe("Leave Lounge and call Kenji?");
    expect(question.confirmLabel).toBe("Leave and call");
  });

  it("says hang up for a call that runs and cancel for one that rings out", () => {
    const dm = (ringingOut: boolean): CallSlot => ({
      kind: "dm",
      callId: CALL_ID,
      peerAccountId: AIKO,
      ringingOut,
    });
    expect(ask(CALL_KENJI, [dm(false)]).title).toBe("Hang up with Aiko and call Kenji?");
    expect(ask(CALL_KENJI, [dm(true)]).title).toBe("Cancel the call to Aiko and call Kenji?");
    expect(ask(JOIN_STAGE, [dm(false)]).title).toBe("Hang up with Aiko and join Lounge?");
    expect(ask(JOIN_STAGE, [dm(true)]).title).toBe("Cancel the call to Aiko and join Lounge?");
    expect(ask(JOIN_STAGE, [dm(true)]).confirmLabel).toBe("Cancel and join");
  });

  it("declines a ring, with or without leaving the channel it comes in on", () => {
    const ring: CallSlot = { kind: "ring", callId: CALL_ID, peerAccountId: AIKO };
    const voice: CallSlot = { kind: "voice", spaceId: SPACE, channelId: LOUNGE };
    expect(ask(CALL_KENJI, [ring]).title).toBe("Decline the call from Aiko and call Kenji?");
    expect(ask(CALL_KENJI, [voice, ring]).title).toBe(
      "Leave Lounge, decline the call from Aiko and call Kenji?",
    );
  });

  it("falls back to a plain phrase for a channel it does not know", () => {
    const unknown = { peer: (id: string) => id, channel: () => null };
    const voice: CallSlot = { kind: "voice", spaceId: SPACE, channelId: LOUNGE };
    expect(callQuestion(text, CALL_KENJI, [voice], unknown).title).toContain("this voice channel");
  });
});

describe("the one-call table, row by row", () => {
  it("row 1: in a voice channel, joining another moves at once, with no question", async () => {
    const h = harness({ voice: voiceIn(LOUNGE) });
    const result = await h.run(JOIN_STAGE);
    expect(result).toEqual({ status: "done", value: "acted" });
    expect(h.questions).toHaveLength(0);
    expect(h.order).toEqual(["act"]);
  });

  it("row 1b: joining the channel it is in does nothing", async () => {
    const h = harness({ voice: voiceIn(LOUNGE) });
    expect(await h.run({ ...JOIN_STAGE, channelId: LOUNGE })).toEqual({ status: "noop" });
    expect(h.order).toEqual([]);
  });

  it("row 2: in a voice channel, calling a friend asks, then leaves and starts", async () => {
    const h = harness({ voice: voiceIn(LOUNGE) });
    const result = await h.run(CALL_KENJI);
    expect(result).toEqual({ status: "done", value: "acted" });
    expect(h.questions.map((question) => question.title)).toEqual(["Leave Lounge and call Kenji?"]);
    expect(h.order).toEqual(["leave", "act"]);
  });

  it("row 2b: declining the question leaves the channel and starts nothing", async () => {
    const h = harness({ voice: voiceIn(LOUNGE), answer: "cancel" });
    expect(await h.run(CALL_KENJI)).toEqual({ status: "cancelled" });
    expect(h.order).toEqual([]);
  });

  it("row 3: a ring accepted from a voice channel leaves it first, without a question", async () => {
    const h = harness({ voice: voiceIn(LOUNGE), dm: callState(RING) });
    expect(await h.run(ACCEPT)).toEqual({ status: "done", value: "acted" });
    expect(h.questions).toHaveLength(0);
    expect(h.order).toEqual(["leave", "act"]);
  });

  it("row 3b: a ring accepted outside a voice channel just accepts", async () => {
    const h = harness({ dm: callState(RING) });
    expect(await h.run(ACCEPT)).toEqual({ status: "done", value: "acted" });
    expect(h.order).toEqual(["act"]);
  });

  it("row 3c: a ring that ended while the channel was left is not accepted, and says so", async () => {
    const h = harness({ voice: voiceIn(LOUNGE), dm: callState(RING) });
    const leave = h.voiceSide.leave;
    h.voiceSide.leave = async () => {
      const left = await leave();
      h.setDm(IDLE_DM_CALL_STATE);
      return left;
    };
    expect(await h.run(ACCEPT)).toEqual({ status: "cancelled" });
    expect(h.order).toEqual(["leave"]);
    expect(h.notices).toEqual([{ tone: "info", title: enCatalog.calls.ringGone }]);
  });

  it("row 3d: a ring that is gone before the accept leaves the channel alone", async () => {
    const h = harness({ voice: voiceIn(LOUNGE) });
    expect(await h.run(ACCEPT)).toEqual({ status: "cancelled" });
    expect(h.order).toEqual([]);
    expect(h.notices.map((notice) => notice.title)).toEqual([enCatalog.calls.ringGone]);
  });

  it.each([
    ["calling", CALLING, "Cancel the call to Aiko and join Stage?"],
    ["ringing", RINGING, "Cancel the call to Aiko and join Stage?"],
    ["connecting", CONNECTING, "Hang up with Aiko and join Stage?"],
    ["in a call", IN_CALL, "Hang up with Aiko and join Stage?"],
  ])("rows 4 and 5: %s, joining a voice channel asks, then hangs up and joins", async (_, phase, title) => {
    const h = harness({ dm: callState(phase) });
    expect(await h.run(JOIN_STAGE)).toEqual({ status: "done", value: "acted" });
    expect(h.questions.map((question) => question.title)).toEqual([title]);
    expect(h.order).toEqual(["hangUp", "act"]);
  });

  it.each([
    ["calling", CALLING, "Cancel the call to Aiko and call Kenji?"],
    ["ringing", RINGING, "Cancel the call to Aiko and call Kenji?"],
    ["connecting", CONNECTING, "Hang up with Aiko and call Kenji?"],
    ["in a call", IN_CALL, "Hang up with Aiko and call Kenji?"],
  ])("row 6: %s with Aiko, calling Kenji asks, then hangs up and calls", async (_, phase, title) => {
    const h = harness({ dm: callState(phase) });
    expect(await h.run(CALL_KENJI)).toEqual({ status: "done", value: "acted" });
    expect(h.questions.map((question) => question.title)).toEqual([title]);
    expect(h.order).toEqual(["hangUp", "act"]);
  });

  it("row 6b: calling the friend already in a call with does nothing", async () => {
    const h = harness({ dm: callState(IN_CALL) });
    expect(await h.run(CALL_AIKO)).toEqual({ status: "noop" });
    expect(h.order).toEqual([]);
  });

  it("row 8: while a ring shows, joining a voice channel is allowed and the ring goes on", async () => {
    const h = harness({ dm: callState(RING) });
    expect(await h.run(JOIN_STAGE)).toEqual({ status: "done", value: "acted" });
    expect(h.questions).toHaveLength(0);
    expect(h.order).toEqual(["act"]);
  });

  it("row 8b: while a ring shows, calling someone else asks to decline it first", async () => {
    const h = harness({ dm: callState(RING) });
    expect(await h.run(CALL_KENJI)).toEqual({ status: "done", value: "acted" });
    expect(h.questions.map((question) => question.title)).toEqual([
      "Decline the call from Aiko and call Kenji?",
    ]);
    expect(h.order).toEqual(["hangUp", "act"]);
  });

  it("row 8c: with a ring and a voice channel, calling leaves the channel and declines the ring", async () => {
    const h = harness({ voice: voiceIn(LOUNGE), dm: callState(RING) });
    expect(await h.run(CALL_KENJI)).toEqual({ status: "done", value: "acted" });
    expect(h.questions.map((question) => question.title)).toEqual([
      "Leave Lounge, decline the call from Aiko and call Kenji?",
    ]);
    expect(h.order).toEqual(["leave", "hangUp", "act"]);
  });

  it("row 8d: while a ring shows, calling the caller is the ring to answer, not a new call", async () => {
    const h = harness({ dm: callState(RING) });
    expect(await h.run(CALL_AIKO)).toEqual({ status: "noop" });
    expect(h.order).toEqual([]);
  });

  it("row 11: a second arbitration while one runs is ignored, then the next one may run", async () => {
    let answer: (result: ConfirmResult<unknown>) => void = () => {};
    const pendingQuestion = new Promise<ConfirmResult<unknown>>((resolve) => (answer = resolve));
    const arbiter = createCallArbiter({
      dm: { read: () => callState(IN_CALL), subscribe: () => () => {}, hangUp: async () => {} },
      share: NO_SHARE,
      names: { peer: (id) => NAMES[id] ?? id, channel: () => "Lounge" },
      messages: () => enCatalog,
      notify: () => {},
      confirm: () => pendingQuestion as Promise<ConfirmResult<never>>,
    });
    const voice: VoiceSide = {
      read: () => voiceIn(null),
      busy: () => false,
      subscribe: () => () => {},
      leave: async () => true,
    };
    const act = vi.fn(async () => "acted");

    const first = arbiter.run(JOIN_STAGE, voice, act);
    expect(await arbiter.run(JOIN_STAGE, voice, act)).toEqual({ status: "ignored" });
    answer({ status: "cancelled" });
    expect(await first).toEqual({ status: "cancelled" });
    expect(act).not.toHaveBeenCalled();

    // The arbiter is free again: this one runs (and asks once more).
    const second = arbiter.run(JOIN_STAGE, voice, act);
    answer({ status: "cancelled" });
    expect(await second).toEqual({ status: "cancelled" });
  });
});

describe("a state change while the question is open", () => {
  it("does not end a call that ended meanwhile, and goes on to act", async () => {
    const h = harness({ dm: callState(IN_CALL), whileAsking: () => h.setDm(IDLE_DM_CALL_STATE) });
    expect(await h.run(CALL_KENJI)).toEqual({ status: "done", value: "acted" });
    expect(h.order).toEqual(["act"]);
  });

  it("ends the same call once it moved on to another phase, and acts", async () => {
    const h = harness({ dm: callState(RINGING), whileAsking: () => h.setDm(callState(IN_CALL)) });
    expect(await h.run(JOIN_STAGE)).toEqual({ status: "done", value: "acted" });
    expect(h.order).toEqual(["hangUp", "act"]);
  });

  it("stops when a different call took the place the person was asked about", async () => {
    const other = { ...IN_CALL, callId: "e".repeat(32), peerAccountId: KENJI };
    const h = harness({ dm: callState(IN_CALL), whileAsking: () => h.setDm(callState(other)) });
    // The host closes the question as stale; nothing is ended and nothing acts.
    expect(await h.run(JOIN_STAGE)).toEqual({ status: "cancelled" });
    expect(h.order).toEqual([]);
  });

  it("stops in the action too, should the host not have closed the question", async () => {
    const h = harness({
      voice: voiceIn(LOUNGE),
      hostChecksTarget: false,
      whileAsking: () => h.setDm(callState(RING)),
    });
    // The ring appeared while asking about leaving the channel: it was not asked about.
    expect(await h.run(CALL_KENJI)).toEqual({ status: "cancelled" });
    expect(h.order).toEqual([]);
    expect(h.dialogMessages).toEqual([enCatalog.calls.askChanged]);
  });

  it("closes the question as stale when a ring appears that it did not name", async () => {
    const h = harness({ voice: voiceIn(LOUNGE), whileAsking: () => h.setDm(callState(RING)) });
    expect(await h.run(CALL_KENJI)).toEqual({ status: "cancelled" });
    expect(h.order).toEqual([]);
  });

  it("goes on when a voice channel is joined meanwhile: a move is no new call", async () => {
    const h = harness({ dm: callState(IN_CALL), whileAsking: () => h.setVoice(voiceIn(LOUNGE)) });
    expect(await h.run(JOIN_STAGE)).toEqual({ status: "done", value: "acted" });
    expect(h.order).toEqual(["hangUp", "act"]);
  });

  it("goes on without leaving when the channel was left meanwhile", async () => {
    const h = harness({ voice: voiceIn(LOUNGE), whileAsking: () => h.setVoice(voiceIn(null)) });
    expect(await h.run(CALL_KENJI)).toEqual({ status: "done", value: "acted" });
    expect(h.order).toEqual(["act"]);
  });

  it("does nothing when the person is where they wanted to be by the time they answer", async () => {
    const h = harness({
      dm: callState(IN_CALL),
      whileAsking: () => {
        h.setDm(IDLE_DM_CALL_STATE);
        h.setVoice(voiceIn(STAGE));
      },
    });
    expect(await h.run(JOIN_STAGE)).toEqual({ status: "noop" });
    expect(h.order).toEqual([]);
  });
});

describe("waiting for a call to end before acting", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  it("acts only once the hung up call has left its slot", async () => {
    const h = harness({ dm: callState(IN_CALL), endsAfterMs: 400 });
    const running = h.run(CALL_KENJI);
    await vi.advanceTimersByTimeAsync(399);
    expect(h.order).toEqual(["hangUp"]);
    await vi.advanceTimersByTimeAsync(1);
    expect(await running).toEqual({ status: "done", value: "acted" });
    expect(h.order).toEqual(["hangUp", "act"]);
  });

  it("gives up on a call that does not end, and tells the person in the question", async () => {
    const h = harness({ dm: callState(IN_CALL), endsAfterMs: CALL_END_TIMEOUT_MS + 1_000 });
    const running = h.run(CALL_KENJI);
    await vi.advanceTimersByTimeAsync(CALL_END_TIMEOUT_MS);
    expect(await running).toEqual({ status: "cancelled" });
    expect(h.order).toEqual(["hangUp"]);
    expect(h.dialogMessages).toEqual([enCatalog.calls.endFailed]);
  });

  it("tells a failure to end an accept's channel with a notice, and does not accept", async () => {
    const h = harness({ voice: voiceIn(LOUNGE), dm: callState(RING) });
    h.voiceSide.leave = async () => false;
    expect(await h.run(ACCEPT)).toEqual({ status: "failed" });
    expect(h.notices).toEqual([{ tone: "warning", title: enCatalog.calls.endFailed }]);
  });

  it("waits for a voice command in flight before leaving the channel", async () => {
    const h = harness({ voice: voiceIn(LOUNGE), dm: callState(RING), voicePending: true });
    const running = h.run(ACCEPT);
    await vi.advanceTimersByTimeAsync(1_000);
    expect(h.order).toEqual([]);
    h.setVoicePending(false);
    expect(await running).toEqual({ status: "done", value: "acted" });
    expect(h.order).toEqual(["leave", "act"]);
  });

  it("does not leave when the voice command in flight never ends", async () => {
    const h = harness({ voice: voiceIn(LOUNGE), dm: callState(RING), voicePending: true });
    const running = h.run(ACCEPT);
    await vi.advanceTimersByTimeAsync(CALL_END_TIMEOUT_MS);
    expect(await running).toEqual({ status: "failed" });
    expect(h.order).toEqual([]);
  });
});

describe("a failure while acting", () => {
  it("shows in the question as the calls catalog's words, and starts nothing", async () => {
    const h = harness({ dm: callState(IN_CALL) });
    const result = await h.arbiter.run(CALL_KENJI, h.voiceSide, async () => {
      throw { code: "dm_call_network_unavailable" };
    });
    expect(result).toEqual({ status: "cancelled" });
    expect(h.dialogMessages).toEqual([enCatalog.calls.errorMessage("dm_call_network_unavailable")]);
  });

  it("reaches the caller as thrown when nothing was in the way", async () => {
    const h = harness();
    await expect(
      h.arbiter.run(CALL_KENJI, h.voiceSide, async () => {
        throw { code: "already_in_call" };
      }),
    ).rejects.toEqual({ code: "already_in_call" });
    // The arbiter is free again.
    expect(await h.run(CALL_KENJI)).toEqual({ status: "done", value: "acted" });
  });

  it("does not act when hanging up the call fails", async () => {
    const h = harness({ dm: callState(IN_CALL), hangUpFails: true });
    expect(await h.run(CALL_KENJI)).toEqual({ status: "cancelled" });
    expect(h.order).toEqual(["hangUp"]);
    expect(h.dialogMessages).toEqual([enCatalog.calls.endFailed]);
  });
});

describe("planCall: a screen share goes with the call it is in", () => {
  const voice = voiceIn(LOUNGE);
  const share: CallSlot = { kind: "share" };

  it("asks before moving to another voice channel while sharing, and ends the share alone", () => {
    expect(planCall(JOIN_STAGE, voice, IDLE_DM_CALL_STATE, true)).toEqual({
      kind: "ask",
      ends: [share],
    });
    // Moving is still direct when nothing is shared.
    expect(planCall(JOIN_STAGE, voice, IDLE_DM_CALL_STATE, false)).toEqual({ kind: "go" });
  });

  it("takes the channel the share is in for already there", () => {
    const join = { ...JOIN_STAGE, channelId: LOUNGE };
    expect(planCall(join, voice, IDLE_DM_CALL_STATE, true)).toEqual({ kind: "same" });
  });

  it("stops the share before it ends the call it is in", () => {
    const held = { kind: "dm", callId: CALL_ID, peerAccountId: AIKO, ringingOut: false };
    expect(planCall(JOIN_STAGE, voiceIn(null), callState(IN_CALL), true)).toEqual({
      kind: "ask",
      ends: [share, held],
    });
    expect(planCall(CALL_KENJI, voiceIn(null), callState(IN_CALL), true)).toEqual({
      kind: "ask",
      ends: [share, held],
    });
    expect(planCall(CALL_KENJI, voice, IDLE_DM_CALL_STATE, true)).toEqual({
      kind: "ask",
      ends: [share, { kind: "voice", spaceId: SPACE, channelId: LOUNGE }],
    });
    expect(planCall(ACCEPT, voice, callState(RING), true)).toEqual({
      kind: "end",
      ends: [share, { kind: "voice", spaceId: SPACE, channelId: LOUNGE }],
    });
  });

  it("does not ask about a share where there is no call for it to be in", () => {
    expect(planCall(JOIN_STAGE, voiceIn(null), IDLE_DM_CALL_STATE, true)).toEqual({ kind: "go" });
    expect(planCall(CALL_KENJI, voiceIn(null), IDLE_DM_CALL_STATE, true)).toEqual({ kind: "go" });
    expect(planCall(CALL_KENJI, voiceIn(null), callState(RING), true)).toEqual({
      kind: "ask",
      ends: [{ kind: "ring", callId: CALL_ID, peerAccountId: AIKO }],
    });
    expect(planCall(ACCEPT, voiceIn(null), callState(RING), true)).toEqual({ kind: "go" });
  });
});

describe("the question that stops a stream", () => {
  const text = enCatalog.calls;
  const names = {
    peer: (id: string) => NAMES[id] ?? id,
    channel: (_space: string, id: string) => CHANNELS[id] ?? null,
  };
  const share: CallSlot = { kind: "share" };

  it("asks the move as the design words it", () => {
    const question = callQuestion(text, JOIN_STAGE, [share], names);
    expect(question.title).toBe("Moving stops your stream. Move to Stage?");
    expect(question.description).toBe("Your screen share ends when you leave this voice channel.");
    expect(question.confirmLabel).toBe("Stop stream and move");
  });

  it("says the stream stops too when the call it is in ends", () => {
    const voice: CallSlot = { kind: "voice", spaceId: SPACE, channelId: LOUNGE };
    const question = callQuestion(text, CALL_KENJI, [share, voice], names);
    expect(question.title).toBe("Leave Lounge and call Kenji?");
    expect(question.description).toBe(
      "You can be in one call at a time. You leave Lounge first. Your screen share stops too.",
    );
    const dm: CallSlot = { kind: "dm", callId: CALL_ID, peerAccountId: AIKO, ringingOut: false };
    expect(callQuestion(text, JOIN_STAGE, [share, dm], names).description).toContain(
      "Your call with Aiko ends first. Your screen share stops too.",
    );
  });

  it("falls back to a plain phrase for a channel it does not know", () => {
    const unknown = { peer: (id: string) => id, channel: () => null };
    expect(callQuestion(text, JOIN_STAGE, [share], unknown).title).toBe(
      "Moving stops your stream. Move to this voice channel?",
    );
  });

  it("is written in Turkish when the app is", () => {
    const turkish = trCatalog.calls;
    const question = callQuestion(turkish, JOIN_STAGE, [share], names);
    expect(question.title).toContain("Stage");
    expect(question.title).not.toBe("Moving stops your stream. Move to Stage?");
    expect(question.confirmLabel).toBe(turkish.confirmStopStreamAndMove);
  });
});

describe("the one-call table with a screen share", () => {
  it("row S1: moving while sharing asks, stops the share, then moves", async () => {
    const h = harness({ voice: voiceIn(LOUNGE), share: "live" });
    const result = await h.run(JOIN_STAGE);
    expect(result).toEqual({ status: "done", value: "acted" });
    expect(h.questions.map((question) => question.title)).toEqual([
      "Moving stops your stream. Move to Stage?",
    ]);
    expect(h.order).toEqual(["stopShare", "act"]);
  });

  it("row S1b: declining the move keeps the share and the channel", async () => {
    const h = harness({ voice: voiceIn(LOUNGE), share: "live", answer: "cancel" });
    expect(await h.run(JOIN_STAGE)).toEqual({ status: "cancelled" });
    expect(h.order).toEqual([]);
  });

  it("row S1c: moving with nothing shared stays direct", async () => {
    const h = harness({ voice: voiceIn(LOUNGE) });
    expect(await h.run(JOIN_STAGE)).toEqual({ status: "done", value: "acted" });
    expect(h.questions).toHaveLength(0);
    expect(h.order).toEqual(["act"]);
  });

  it("row S2: calling a friend from a channel while sharing stops the share, leaves, then calls", async () => {
    const h = harness({ voice: voiceIn(LOUNGE), share: "live" });
    expect(await h.run(CALL_KENJI)).toEqual({ status: "done", value: "acted" });
    expect(h.questions.map((question) => question.title)).toEqual(["Leave Lounge and call Kenji?"]);
    expect(h.questions[0]?.description).toContain("Your screen share stops too.");
    expect(h.order).toEqual(["stopShare", "leave", "act"]);
  });

  it("row S3: a ring accepted while sharing stops the share and leaves the channel, without a question", async () => {
    const h = harness({ voice: voiceIn(LOUNGE), dm: callState(RING), share: "live" });
    expect(await h.run(ACCEPT)).toEqual({ status: "done", value: "acted" });
    expect(h.questions).toHaveLength(0);
    expect(h.order).toEqual(["stopShare", "leave", "act"]);
  });

  it("row S4: joining a channel from a call that shares hangs up after stopping the share", async () => {
    const h = harness({ dm: callState(IN_CALL), share: "live" });
    expect(await h.run(JOIN_STAGE)).toEqual({ status: "done", value: "acted" });
    expect(h.questions.map((question) => question.title)).toEqual([
      "Hang up with Aiko and join Stage?",
    ]);
    expect(h.order).toEqual(["stopShare", "hangUp", "act"]);
  });

  it("row S5: a share that ended while the question was open is not stopped again", async () => {
    const h = harness({
      voice: voiceIn(LOUNGE),
      share: "live",
      whileAsking: () => h.setShare(null),
    });
    expect(await h.run(JOIN_STAGE)).toEqual({ status: "done", value: "acted" });
    expect(h.order).toEqual(["act"]);
  });

  it("row S6: a share that goes live under a question that did not name it stops the action", async () => {
    const h = harness({
      voice: voiceIn(LOUNGE),
      whileAsking: () => h.setShare("live"),
    });
    expect(await h.run(CALL_KENJI)).toEqual({ status: "cancelled" });
    expect(h.order).toEqual([]);
  });

  it("row S6b: the same in the action, should the host not have closed the question", async () => {
    const h = harness({
      voice: voiceIn(LOUNGE),
      hostChecksTarget: false,
      whileAsking: () => h.setShare("live"),
    });
    expect(await h.run(CALL_KENJI)).toEqual({ status: "cancelled" });
    expect(h.order).toEqual([]);
    expect(h.dialogMessages).toEqual([enCatalog.calls.askChanged]);
  });

  it("row S7: an open source picker is taken back as the action runs", async () => {
    const h = harness({ voice: voiceIn(LOUNGE), share: "picking" });
    expect(await h.run(JOIN_STAGE)).toEqual({ status: "done", value: "acted" });
    expect(h.questions).toHaveLength(0);
    expect(h.order).toEqual(["stopShare", "act"]);
  });

  it("row S7b: joining the channel the device is in leaves the picker alone", async () => {
    const h = harness({ voice: voiceIn(LOUNGE), share: "picking" });
    expect(await h.run({ ...JOIN_STAGE, channelId: LOUNGE })).toEqual({ status: "noop" });
    expect(h.order).toEqual([]);
  });

  it("row S8: a share that does not stop is told in the question, and nothing moves", async () => {
    vi.useFakeTimers();
    const h = harness({ voice: voiceIn(LOUNGE), share: "live", shareStays: true });
    const running = h.run(JOIN_STAGE);
    await vi.advanceTimersByTimeAsync(CALL_END_TIMEOUT_MS);
    expect(await running).toEqual({ status: "cancelled" });
    expect(h.order).toEqual(["stopShare"]);
    expect(h.dialogMessages).toEqual([enCatalog.calls.endFailed]);
  });

  it("row S9: a share that stops on its own while the arbiter waits lets the move go on", async () => {
    vi.useFakeTimers();
    const h = harness({ voice: voiceIn(LOUNGE), share: "live", shareStays: true });
    const running = h.run(JOIN_STAGE);
    await vi.advanceTimersByTimeAsync(1_000);
    h.setShare(null);
    expect(await running).toEqual({ status: "done", value: "acted" });
    expect(h.order).toEqual(["stopShare", "act"]);
  });
});

describe("end: calls named by the question of another action", () => {
  const share: CallSlot = { kind: "share" };
  const lounge: CallSlot = { kind: "voice", spaceId: SPACE, channelId: LOUNGE };
  const dm: CallSlot = { kind: "dm", callId: CALL_ID, peerAccountId: AIKO, ringingOut: false };

  it("ends the share, then the channel, then a DM call, in the order given, and asks nothing", async () => {
    const h = harness({ voice: voiceIn(LOUNGE), dm: callState(IN_CALL), share: "live" });
    expect(await h.arbiter.end([share, lounge, dm], h.voiceSide)).toBe(true);
    expect(h.order).toEqual(["stopShare", "leave", "hangUp"]);
    expect(h.questions).toHaveLength(0);
  });

  it("ends only what is still there: a call that ended meanwhile is not ended again", async () => {
    const h = harness();
    expect(await h.arbiter.end([share, lounge, dm], h.voiceSide)).toBe(true);
    expect(h.order).toEqual([]);
  });

  it("says a call did not end, and goes no further", async () => {
    const h = harness({ voice: voiceIn(LOUNGE), dm: callState(IN_CALL), share: "live" });
    h.voiceSide.leave = async () => false;
    expect(await h.arbiter.end([share, lounge, dm], h.voiceSide)).toBe(false);
    expect(h.order).toEqual(["stopShare"]);
  });

  it("waits for a voice command in flight, and gives up on one that never ends", async () => {
    vi.useFakeTimers();
    const waiting = harness({ voice: voiceIn(LOUNGE), voicePending: true });
    const ending = waiting.arbiter.end([lounge], waiting.voiceSide);
    await vi.advanceTimersByTimeAsync(1_000);
    expect(waiting.order).toEqual([]);
    waiting.setVoicePending(false);
    expect(await ending).toBe(true);
    expect(waiting.order).toEqual(["leave"]);

    const stuck = harness({ voice: voiceIn(LOUNGE), voicePending: true });
    const giving = stuck.arbiter.end([lounge], stuck.voiceSide);
    await vi.advanceTimersByTimeAsync(CALL_END_TIMEOUT_MS);
    expect(await giving).toBe(false);
    expect(stuck.order).toEqual([]);
  });
});
