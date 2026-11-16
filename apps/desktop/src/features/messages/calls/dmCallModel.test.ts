import { describe, expect, it } from "vitest";

import {
  DM_CALL_OUTCOMES,
  type DmCall,
  type DmCallDirection,
  type DmCallLogEntry,
  type DmCallOutcome,
  type DmCallState,
} from "../../../bridge/dmCallsBridge";
import { enCatalog } from "../../../i18n/catalogs/en";
import { trCatalog } from "../../../i18n/catalogs/tr";

import {
  IDLE_DM_CALL_STATE,
  dmCallButtonState,
  dmCallDisplay,
  dmCallEndNotice,
  dmCallHasControls,
  dmCallHeldStage,
  dmCallHoldsSlot,
  dmCallLengthSeconds,
  dmCallLineModel,
  dmCallNeedsPermission,
  dmCallRing,
  dmCallSpeakingKey,
  dmCallStage,
  dmCallStateText,
  dmCallWith,
  isRingingOut,
  type DmCallDisplay,
  type DmCallNoticeKind,
} from "./dmCallModel";

const PEER = "a".repeat(64);
const OTHER = "b".repeat(64);

function call(overrides: Partial<DmCall> = {}): DmCall {
  return {
    callId: "1".repeat(32),
    peerAccountId: PEER,
    video: false,
    direction: "outgoing",
    phase: "ringing",
    startedAtMs: 1_000,
    connectedAtMs: null,
    peerRinging: false,
    ...overrides,
  };
}

function state(overrides: Partial<DmCallState> = {}): DmCallState {
  return { ...IDLE_DM_CALL_STATE, call: call(), ...overrides };
}

function entry(
  outcome: DmCallOutcome,
  direction: DmCallDirection,
  overrides: Partial<DmCallLogEntry> = {},
): DmCallLogEntry {
  return {
    callId: "2".repeat(32),
    peerAccountId: PEER,
    video: false,
    direction,
    outcome,
    startedAtMs: 1_000,
    connectedAtMs: null,
    endedAtMs: 2_000,
    durationMs: 0,
    ...overrides,
  };
}

describe("the stage of a call (every phase of the state machine)", () => {
  const cases: [Partial<DmCall>, ReturnType<typeof dmCallStage>][] = [
    [{ direction: "outgoing", phase: "ringing", peerRinging: false }, "calling"],
    [{ direction: "outgoing", phase: "ringing", peerRinging: true }, "ringing"],
    [{ direction: "outgoing", phase: "connecting" }, "connecting"],
    [{ direction: "outgoing", phase: "in_call", connectedAtMs: 5 }, "in_call"],
    [{ direction: "incoming", phase: "ringing" }, "incoming"],
    [{ direction: "incoming", phase: "connecting" }, "connecting"],
    [{ direction: "incoming", phase: "in_call", connectedAtMs: 5 }, "in_call"],
  ];

  it.each(cases)("reads %j as %s", (overrides, expected) => {
    expect(dmCallStage(call(overrides))).toBe(expected);
  });

  it("holds the one-call slot in every stage but an unanswered ring", () => {
    expect(dmCallHoldsSlot(call({ direction: "incoming", phase: "ringing" }))).toBe(false);
    for (const [overrides] of cases.filter(([, stage]) => stage !== "incoming")) {
      expect(dmCallHoldsSlot(call(overrides))).toBe(true);
    }
  });

  it("tells a call ringing out from the rest", () => {
    expect(isRingingOut("calling")).toBe(true);
    expect(isRingingOut("ringing")).toBe(true);
    expect(isRingingOut("incoming")).toBe(false);
    expect(isRingingOut("connecting")).toBe(false);
    expect(isRingingOut("in_call")).toBe(false);
  });

  it("gives the panel a held stage, and none for a ring", () => {
    expect(dmCallHeldStage(call({ peerRinging: true }))).toBe("ringing");
    expect(dmCallHeldStage(call({ direction: "incoming" }))).toBeNull();
    expect(dmCallHeldStage(call({ direction: "incoming", phase: "connecting" }))).toBe(
      "connecting",
    );
  });

  it("finds the call with a friend, the ring that shows, and whether there is media to control", () => {
    expect(dmCallWith(state(), PEER)?.peerAccountId).toBe(PEER);
    expect(dmCallWith(state(), OTHER)).toBeNull();
    expect(dmCallWith(IDLE_DM_CALL_STATE, PEER)).toBeNull();

    const ringing = state({ call: call({ direction: "incoming" }) });
    expect(dmCallRing(ringing)?.direction).toBe("incoming");
    expect(dmCallRing(state())).toBeNull();
    expect(dmCallRing(IDLE_DM_CALL_STATE)).toBeNull();

    expect(dmCallHasControls(state())).toBe(true);
    expect(dmCallHasControls(ringing)).toBe(false);
    expect(dmCallHasControls(IDLE_DM_CALL_STATE)).toBe(false);
  });

  it("asks the permission step only for a native answer that is still waiting", () => {
    const waiting = state({
      call: call({ direction: "incoming", phase: "connecting" }),
      permissionPending: true,
    });
    expect(dmCallNeedsPermission(waiting)).toBe(true);
    expect(dmCallNeedsPermission({ ...waiting, permissionPending: false })).toBe(false);
    expect(dmCallNeedsPermission({ ...waiting, call: null })).toBe(false);
    expect(dmCallNeedsPermission({
      ...waiting,
      call: call({ direction: "incoming", phase: "ringing" }),
    })).toBe(false);
    expect(dmCallNeedsPermission(IDLE_DM_CALL_STATE)).toBe(false);
  });
});

describe("what the panel and the view say", () => {
  it("names every held stage and whether audio runs", () => {
    expect(dmCallDisplay("calling", null)).toBe("calling");
    expect(dmCallDisplay("ringing", null)).toBe("ringing");
    expect(dmCallDisplay("connecting", null)).toBe("connecting");
    expect(dmCallDisplay("in_call", null)).toBe("connected");
    expect(dmCallDisplay("in_call", "device_unavailable")).toBe("no_audio");
    // A media error before the call runs does not change what the call is doing.
    expect(dmCallDisplay("connecting", "audio_failed")).toBe("connecting");
  });

  it.each<[DmCallDisplay, string, string]>([
    ["calling", "Calling Aiko…", "Aiko aranıyor…"],
    ["ringing", "Ringing Aiko…", "Aiko kişisinde çalıyor…"],
    ["connecting", "Connecting to Aiko…", "Aiko ile bağlanılıyor…"],
    ["connected", "In call with Aiko", "Aiko ile aramadasın"],
    ["no_audio", "In call with Aiko", "Aiko ile aramadasın"],
  ])("words %s for the panel and the chip in both languages", (display, en, tr) => {
    expect(dmCallStateText(enCatalog.calls, display, "Aiko")).toBe(en);
    expect(dmCallStateText(trCatalog.calls, display, "Aiko")).toBe(tr);
  });
});

describe("the call button of a conversation", () => {
  const input = { call: null, pending: false, networkReady: true, peerAccountId: PEER };

  it("starts a call when nothing is in the way", () => {
    expect(dmCallButtonState(input)).toBe("ready");
  });

  it("waits on a command in flight, and on a network that is not ready", () => {
    expect(dmCallButtonState({ ...input, pending: true })).toBe("pending");
    expect(dmCallButtonState({ ...input, networkReady: false })).toBe("offline");
    expect(dmCallButtonState({ ...input, pending: true, networkReady: false })).toBe("pending");
  });

  it("says what the call with this friend is doing, whatever else runs", () => {
    const busy = { ...input, pending: true, networkReady: false };
    expect(dmCallButtonState({ ...busy, call: call() })).toBe("calling");
    expect(dmCallButtonState({ ...busy, call: call({ peerRinging: true }) })).toBe("calling");
    expect(dmCallButtonState({ ...busy, call: call({ direction: "incoming" }) })).toBe(
      "incoming",
    );
    expect(dmCallButtonState({ ...busy, call: call({ phase: "connecting" }) })).toBe("in_call");
    expect(
      dmCallButtonState({ ...busy, call: call({ phase: "in_call", connectedAtMs: 4 }) }),
    ).toBe("in_call");
  });

  it("stays ready when the call is with someone else: starting asks first", () => {
    expect(dmCallButtonState({ ...input, call: call({ peerAccountId: OTHER }) })).toBe("ready");
  });
});

describe("the line a finished call leaves in the conversation", () => {
  it("gives every outcome of either direction an icon and a tint", () => {
    const expected: Record<DmCallOutcome, Record<DmCallDirection, [string, boolean]>> = {
      completed: { outgoing: ["outgoing", false], incoming: ["incoming", false] },
      missed: { outgoing: ["missed", true], incoming: ["missed", true] },
      no_answer: { outgoing: ["off", false], incoming: ["off", false] },
      declined: { outgoing: ["off", false], incoming: ["off", false] },
      declined_try_later: { outgoing: ["off", false], incoming: ["off", false] },
      busy: { outgoing: ["off", false], incoming: ["missed", true] },
      unavailable: { outgoing: ["off", false], incoming: ["off", false] },
      cancelled: { outgoing: ["off", false], incoming: ["off", false] },
      answered_elsewhere: { outgoing: ["forwarded", false], incoming: ["forwarded", false] },
      failed: { outgoing: ["off", true], incoming: ["off", true] },
    };
    expect(Object.keys(expected).sort()).toEqual([...DM_CALL_OUTCOMES].sort());
    for (const outcome of DM_CALL_OUTCOMES) {
      for (const direction of ["outgoing", "incoming"] as const) {
        const [icon, attention] = expected[outcome][direction];
        expect(dmCallLineModel(outcome, direction), `${outcome} ${direction}`).toEqual({
          icon,
          attention,
        });
      }
    }
  });

  it("counts a call's length in whole seconds, never below zero", () => {
    expect(dmCallLengthSeconds(724_000)).toBe(724);
    expect(dmCallLengthSeconds(724_999)).toBe(724);
    expect(dmCallLengthSeconds(0)).toBe(0);
    expect(dmCallLengthSeconds(-5)).toBe(0);
  });
});

describe("the notice a finished call earns", () => {
  const expected: Record<DmCallOutcome, Record<DmCallDirection, DmCallNoticeKind | null>> = {
    completed: { outgoing: null, incoming: null },
    missed: { outgoing: null, incoming: "missed" },
    no_answer: { outgoing: "no_answer", incoming: null },
    declined: { outgoing: "declined", incoming: null },
    declined_try_later: { outgoing: "declined_try_later", incoming: null },
    busy: { outgoing: "busy", incoming: "busy_incoming" },
    unavailable: { outgoing: "unavailable", incoming: null },
    cancelled: { outgoing: null, incoming: null },
    answered_elsewhere: { outgoing: null, incoming: "answered_elsewhere" },
    failed: { outgoing: "failed", incoming: "failed" },
  };

  it("covers every outcome of either direction", () => {
    expect(Object.keys(expected).sort()).toEqual([...DM_CALL_OUTCOMES].sort());
    for (const outcome of DM_CALL_OUTCOMES) {
      for (const direction of ["outgoing", "incoming"] as const) {
        expect(dmCallEndNotice(entry(outcome, direction)), `${outcome} ${direction}`).toBe(
          expected[outcome][direction],
        );
      }
    }
  });
});

describe("dmCallSpeakingKey", () => {
  const callId = "a".repeat(32);
  const self = "b".repeat(64);
  const friend = "c".repeat(64);

  it("keys who speaks in the call the same whatever their order", () => {
    const both = [{ accountId: friend }, { accountId: self }];
    expect(dmCallSpeakingKey({ callId, speakers: both }, callId)).toBe(`${self},${friend}`);
    expect(dmCallSpeakingKey({ callId, speakers: [...both].reverse() }, callId)).toBe(
      `${self},${friend}`,
    );
    expect(dmCallSpeakingKey({ callId, speakers: [] }, callId)).toBe("");
  });

  it("keys nobody for another call's set and outside a call", () => {
    const speakers = [{ accountId: friend }];
    expect(dmCallSpeakingKey({ callId: "d".repeat(32), speakers }, callId)).toBe("");
    expect(dmCallSpeakingKey({ callId: null, speakers: [] }, callId)).toBe("");
  });
});
