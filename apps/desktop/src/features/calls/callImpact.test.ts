import { describe, expect, it, vi } from "vitest";

import type { DmCall, DmCallState } from "../../bridge/dmCallsBridge";
import type { StreamPeer } from "../../bridge/screenShareBridge";
import type { ScopedVoiceState } from "../../bridge/scopedVoiceBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import { IDLE_DM_CALL_STATE } from "../messages/calls/dmCallModel";

import { createCallArbiter, type DmSide, type ShareSide, type VoiceSide } from "./callArbiter";
import {
  CALL_NOT_ENDED,
  endChannelCall,
  endPersonCalls,
  endPersonCallsAfter,
  endSpaceCall,
  heldPersonCalls,
  heldSpaceCall,
  personCallLines,
  personCallLinesNow,
  personCallsOf,
  spaceCallLine,
  spaceCallOf,
  spaceCallSlots,
  withCallLines,
  type CallImpactDeps,
} from "./callImpact";

const SPACE = "1".repeat(64);
const OTHER_SPACE = "9".repeat(64);
const LOUNGE = "2".repeat(64);
const STAGE = "3".repeat(64);
const AIKO = "a".repeat(64);
const KENJI = "b".repeat(64);
const CALL_ID = "c".repeat(32);

function voiceIn(spaceId: string | null, channelId = LOUNGE): ScopedVoiceState {
  return {
    channel: spaceId === null ? null : { spaceId, channelId, muted: false, deafened: false },
    mediaActive: spaceId !== null,
    mediaError: null,
    call: { forwarded: false, relayingFor: 0, notice: null },
  } as ScopedVoiceState;
}

function callState(peer: string, overrides: Partial<DmCall> = {}): DmCallState {
  return {
    ...IDLE_DM_CALL_STATE,
    call: {
      callId: CALL_ID,
      peerAccountId: peer,
      direction: "outgoing",
      phase: "in_call",
      startedAtMs: 1_000,
      connectedAtMs: 2_000,
      peerRinging: false,
      ...overrides,
    },
  };
}

const RING: Partial<DmCall> = { direction: "incoming", phase: "ringing", connectedAtMs: null };
const CALLING: Partial<DmCall> = { phase: "ringing", connectedAtMs: null, peerRinging: false };
const RINGING: Partial<DmCall> = { phase: "ringing", connectedAtMs: null, peerRinging: true };
const CONNECTING: Partial<DmCall> = { phase: "connecting", connectedAtMs: null };

const channelName = (_spaceId: string, channelId: string) => (channelId === LOUNGE ? "Lounge" : null);

/**
 * The real arbiter on in-memory sides: the order things ended in, and the state each side is in.
 * The confirm is never reached, since ending asks nothing.
 */
function desk(
  options: {
    voice?: ScopedVoiceState;
    dm?: DmCallState;
    sharing?: boolean;
    watching?: StreamPeer | null;
    leaveFails?: boolean;
    hangUpFails?: boolean;
  } = {},
) {
  let voice = options.voice ?? voiceIn(null);
  let dm = options.dm ?? IDLE_DM_CALL_STATE;
  let sharing = options.sharing ?? false;
  let watching = options.watching ?? null;
  const listeners = new Set<() => void>();
  const changed = () => [...listeners].forEach((listener) => listener());
  const subscribe = (listener: () => void) => {
    listeners.add(listener);
    return () => listeners.delete(listener);
  };
  const order: string[] = [];

  const voiceSide: VoiceSide = {
    read: () => voice,
    busy: () => false,
    subscribe,
    async leave() {
      order.push("leaveVoice");
      if (options.leaveFails === true) return false;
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
      dm = IDLE_DM_CALL_STATE;
      changed();
    },
  };
  const shareSide: ShareSide = {
    sharing: () => sharing,
    picking: () => false,
    subscribe,
    async stop() {
      order.push("stopShare");
      sharing = false;
      changed();
    },
  };
  const arbiter = createCallArbiter({
    dm: dmSide,
    share: shareSide,
    names: { peer: (id) => id, channel: channelName },
    messages: () => enCatalog,
    notify: () => undefined,
    confirm: async () => {
      throw new Error("ending a call asks nothing");
    },
  });
  const deps: CallImpactDeps = {
    ender: arbiter,
    voice: voiceSide,
    share: shareSide,
    dm: () => dm,
    watching: () => watching,
    async stopWatching() {
      order.push("stopWatching");
      watching = null;
    },
    channelName,
  };
  return { deps, order, setVoice: (next: ScopedVoiceState) => (voice = next) };
}

describe("spaceCallOf: the call this device holds in a Space", () => {
  it("finds the call in that Space, with the channel's name and whether it carries a share", () => {
    expect(spaceCallOf(voiceIn(SPACE), false, SPACE, channelName)).toEqual({
      spaceId: SPACE,
      channelId: LOUNGE,
      channel: "Lounge",
      sharing: false,
    });
    expect(spaceCallOf(voiceIn(SPACE), true, SPACE, channelName)?.sharing).toBe(true);
    // A channel this device never learned the name of has none.
    expect(spaceCallOf(voiceIn(SPACE, "3".repeat(64)), false, SPACE, channelName)?.channel).toBeNull();
  });

  it("finds nothing for a call in another Space, or no call at all", () => {
    expect(spaceCallOf(voiceIn(OTHER_SPACE), false, SPACE, channelName)).toBeNull();
    expect(spaceCallOf(voiceIn(null), false, SPACE, channelName)).toBeNull();
    expect(spaceCallOf(null, false, SPACE, channelName)).toBeNull();
  });

  it("ends the share before the call it is in, so it ends as the person's own stop", () => {
    const call = spaceCallOf(voiceIn(SPACE), true, SPACE, channelName);
    expect(call && spaceCallSlots(call)).toEqual([
      { kind: "share" },
      { kind: "voice", spaceId: SPACE, channelId: LOUNGE },
    ]);
    const plain = spaceCallOf(voiceIn(SPACE), false, SPACE, channelName);
    expect(plain && spaceCallSlots(plain)).toEqual([
      { kind: "voice", spaceId: SPACE, channelId: LOUNGE },
    ]);
  });

  it("says what ends, naming the channel and the stream, in English and Turkish", () => {
    const named = { spaceId: SPACE, channelId: LOUNGE, channel: "Lounge", sharing: false };
    expect(spaceCallLine(enCatalog.calls, named)).toBe("This ends your call in Lounge.");
    expect(spaceCallLine(enCatalog.calls, { ...named, sharing: true })).toBe(
      "This ends your call in Lounge and stops your stream.",
    );
    expect(spaceCallLine(enCatalog.calls, { ...named, channel: null })).toBe("This ends your call.");
    expect(spaceCallLine(trCatalog.calls, named)).toBe("Bu, Lounge kanalındaki görüşmeni bitirir.");
    expect(spaceCallLine(trCatalog.calls, { ...named, sharing: true, channel: null })).toBe(
      "Bu, görüşmeni bitirir ve yayınını durdurur.",
    );
  });
});

describe("endSpaceCall: leaving or deleting a Space while in its call", () => {
  it("stops the share, then leaves the channel, and says the call is over", async () => {
    const { deps, order } = desk({ voice: voiceIn(SPACE), sharing: true });
    await expect(endSpaceCall(SPACE, deps)).resolves.toBe(true);
    expect(order).toEqual(["stopShare", "leaveVoice"]);
    expect(heldSpaceCall(SPACE, deps)).toBeNull();
  });

  it("leaves a call without a share by leaving the channel alone", async () => {
    const { deps, order } = desk({ voice: voiceIn(SPACE) });
    await expect(endSpaceCall(SPACE, deps)).resolves.toBe(true);
    expect(order).toEqual(["leaveVoice"]);
  });

  it("touches a call in another Space, or none, not at all", async () => {
    const elsewhere = desk({ voice: voiceIn(OTHER_SPACE), sharing: true });
    await expect(endSpaceCall(SPACE, elsewhere.deps)).resolves.toBe(true);
    expect(elsewhere.order).toEqual([]);
    const idle = desk();
    await expect(endSpaceCall(SPACE, idle.deps)).resolves.toBe(true);
    expect(idle.order).toEqual([]);
  });

  it("reads the call as it is when the person says yes: one that ended meanwhile is not ended", async () => {
    const { deps, order, setVoice } = desk({ voice: voiceIn(SPACE) });
    expect(heldSpaceCall(SPACE, deps)).not.toBeNull();
    setVoice(voiceIn(null));
    await expect(endSpaceCall(SPACE, deps)).resolves.toBe(true);
    expect(order).toEqual([]);
  });

  it("stops the action when the call would not end", async () => {
    const { deps } = desk({ voice: voiceIn(SPACE), leaveFails: true });
    await expect(endSpaceCall(SPACE, deps)).resolves.toBe(false);
  });
});

describe("endChannelCall: deleting a channel while in its call", () => {
  it("ends the call when it is in that channel, share first", async () => {
    const { deps, order } = desk({ voice: voiceIn(SPACE, LOUNGE), sharing: true });
    await expect(endChannelCall(SPACE, LOUNGE, deps)).resolves.toBe(true);
    expect(order).toEqual(["stopShare", "leaveVoice"]);
  });

  it("leaves a call in another channel of the Space going", async () => {
    const { deps, order } = desk({ voice: voiceIn(SPACE, STAGE), sharing: true });
    await expect(endChannelCall(SPACE, LOUNGE, deps)).resolves.toBe(true);
    expect(order).toEqual([]);
    expect(heldSpaceCall(SPACE, deps)?.channelId).toBe(STAGE);
  });

  it("says the call did not end when it would not", async () => {
    const { deps } = desk({ voice: voiceIn(SPACE, LOUNGE), leaveFails: true });
    await expect(endChannelCall(SPACE, LOUNGE, deps)).resolves.toBe(false);
  });
});

describe("the error of an action held back by a call that would not end", () => {
  it("has its own code, said in plain words in English and Turkish", () => {
    expect(CALL_NOT_ENDED).toBe("call_not_ended");
    expect(enCatalog.scopedSpaces.errorMessage(CALL_NOT_ENDED)).toBe(enCatalog.calls.endFailed);
    expect(trCatalog.scopedSpaces.errorMessage(CALL_NOT_ENDED)).toBe(trCatalog.calls.endFailed);
    // The Space management words fall back to the Spaces' own.
    expect(enCatalog.spaceManage.errorMessage(CALL_NOT_ENDED)).toBe(enCatalog.calls.endFailed);
  });
});

describe("personCallsOf: the calls this device has with one person", () => {
  it("finds the DM call with them in every phase that holds the device's call slot", () => {
    for (const phase of [CALLING, RINGING, CONNECTING, {}]) {
      const calls = personCallsOf(callState(AIKO, phase), null, AIKO);
      expect(calls.dm?.kind).toBe("dm");
      expect(calls.dm).toMatchObject({ callId: CALL_ID, peerAccountId: AIKO });
    }
  });

  it("finds a ring from them, which holds nothing", () => {
    const calls = personCallsOf(callState(AIKO, RING), null, AIKO);
    expect(calls.dm).toEqual({ kind: "ring", callId: CALL_ID, peerAccountId: AIKO });
  });

  it("leaves a call with someone else, and no call, alone", () => {
    expect(personCallsOf(callState(KENJI), null, AIKO).dm).toBeNull();
    expect(personCallsOf(IDLE_DM_CALL_STATE, null, AIKO)).toEqual({ dm: null, watching: false });
  });

  it("finds the stream of theirs this device watches, by the account and not the device", () => {
    const sharer: StreamPeer = { accountId: AIKO, deviceId: "d".repeat(64) };
    expect(personCallsOf(IDLE_DM_CALL_STATE, sharer, AIKO).watching).toBe(true);
    expect(personCallsOf(IDLE_DM_CALL_STATE, sharer, KENJI).watching).toBe(false);
    expect(personCallsOf(IDLE_DM_CALL_STATE, null, AIKO).watching).toBe(false);
  });

  it("counts the watched stream only for an action that stops it", () => {
    const sharer: StreamPeer = { accountId: AIKO, deviceId: "d".repeat(64) };
    const { deps } = desk({ watching: sharer });
    expect(heldPersonCalls(AIKO, true, deps).watching).toBe(true);
    expect(heldPersonCalls(AIKO, false, deps).watching).toBe(false);
  });
});

describe("personCallLines: what a block or the end of a friendship adds to its question", () => {
  const sharer: StreamPeer = { accountId: AIKO, deviceId: "d".repeat(64) };

  it("names the call that ends, the ring that is declined and the stream that stops", () => {
    const text = enCatalog.calls;
    expect(personCallLines(text, "Aiko", personCallsOf(callState(AIKO), null, AIKO))).toEqual([
      "This also ends your call with Aiko.",
    ]);
    expect(personCallLines(text, "Aiko", personCallsOf(callState(AIKO, RING), null, AIKO))).toEqual([
      "This also declines the call from Aiko.",
    ]);
    expect(personCallLines(text, "Aiko", personCallsOf(callState(AIKO), sharer, AIKO))).toEqual([
      "This also ends your call with Aiko.",
      "This also stops the stream you are watching from Aiko.",
    ]);
  });

  it("adds nothing when there is nothing to end, and speaks Turkish", () => {
    const idle = personCallsOf(IDLE_DM_CALL_STATE, null, AIKO);
    expect(personCallLines(enCatalog.calls, "Aiko", idle)).toEqual([]);
    const both = personCallsOf(callState(AIKO), sharer, AIKO);
    expect(personCallLines(trCatalog.calls, "Aiko", both)).toEqual([
      "Bu ayrıca Aiko ile görüşmeni de bitirir.",
      "Bu ayrıca Aiko kişisinden izlediğin yayını da durdurur.",
    ]);
  });

  it("joins the sentences to the question's own description", () => {
    expect(withCallLines("You lose access.", ["This ends your call."])).toBe(
      "You lose access. This ends your call.",
    );
    expect(withCallLines("You lose access.", [])).toBe("You lose access.");
  });
});

describe("endPersonCalls: blocking someone, or ending a friendship, while in a call with them", () => {
  const sharer: StreamPeer = { accountId: AIKO, deviceId: "d".repeat(64) };

  it("stops the stream, then hangs the DM call up", async () => {
    const { deps, order } = desk({ dm: callState(AIKO), watching: sharer });
    await expect(endPersonCalls(AIKO, true, deps)).resolves.toBe(true);
    expect(order).toEqual(["stopWatching", "hangUp"]);
    expect(heldPersonCalls(AIKO, true, deps)).toEqual({ dm: null, watching: false });
  });

  it("declines a ring from them the same way", async () => {
    const { deps, order } = desk({ dm: callState(AIKO, RING) });
    await expect(endPersonCalls(AIKO, true, deps)).resolves.toBe(true);
    expect(order).toEqual(["hangUp"]);
  });

  it("leaves the stream alone when ending a friendship does not stop it", async () => {
    const { deps, order } = desk({ watching: sharer });
    await expect(endPersonCalls(AIKO, false, deps)).resolves.toBe(true);
    expect(order).toEqual([]);
  });

  it("leaves a call with someone else alone", async () => {
    const { deps, order } = desk({ dm: callState(KENJI) });
    await expect(endPersonCalls(AIKO, true, deps)).resolves.toBe(true);
    expect(order).toEqual([]);
    expect(deps.dm().call?.peerAccountId).toBe(KENJI);
  });

  it("reads the calls as they are now: a call that ended meanwhile is not hung up again", async () => {
    const hangUp = vi.fn();
    const { deps } = desk({ dm: IDLE_DM_CALL_STATE });
    const spy: CallImpactDeps = { ...deps, ender: { end: hangUp } };
    await expect(endPersonCalls(AIKO, true, spy)).resolves.toBe(true);
    expect(hangUp).not.toHaveBeenCalled();
  });

  it("says the call did not end when the hang-up failed", async () => {
    const { deps } = desk({ dm: callState(AIKO), hangUpFails: true });
    await expect(endPersonCalls(AIKO, true, deps)).resolves.toBe(false);
  });
});

describe("endPersonCallsAfter: the block or the end of the friendship already went through", () => {
  it("ends the calls without a word when they end", async () => {
    const { deps, order } = desk({ dm: callState(AIKO) });
    const tell = vi.fn();
    await endPersonCallsAfter(AIKO, true, deps, tell, () => enCatalog.calls);
    expect(order).toEqual(["hangUp"]);
    expect(tell).not.toHaveBeenCalled();
  });

  it("tells the person, in a notice, when a call would not end", async () => {
    const { deps } = desk({ dm: callState(AIKO), hangUpFails: true });
    const tell = vi.fn();
    await endPersonCallsAfter(AIKO, true, deps, tell, () => enCatalog.calls);
    expect(tell).toHaveBeenCalledWith("The current call didn't end. Try again.");
  });

  it("finds the lines a question about the person adds, from the calls as they are now", () => {
    const { deps } = desk({ dm: callState(AIKO) });
    expect(personCallLinesNow(enCatalog.calls, "Aiko", AIKO, true, deps)).toEqual([
      "This also ends your call with Aiko.",
    ]);
    expect(personCallLinesNow(enCatalog.calls, "Kenji", KENJI, true, deps)).toEqual([]);
  });
});
