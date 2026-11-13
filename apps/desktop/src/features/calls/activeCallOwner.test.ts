import { expect, it } from "vitest";
import { activeCallOwner, heldCallOwner } from "./activeCallOwner";
import { createDmCallStore } from "../messages/calls/dmCallStore";
import { createScopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";
import type { ScopedVoiceState } from "../../bridge/scopedVoiceBridge";

it("keeps joined voice during an incoming ring and hands media over only on acceptance", () => {
  const voice = createScopedVoiceStore(), dm = createDmCallStore();
  const read = () => activeCallOwner(voice.getState(), dm.getState());
  expect(read()).toBeNull();
  voice.setState({ voice: { channel: { joinId: "joined" } } as ScopedVoiceState });
  dm.setState({ state: { ...dm.getState().state, call: {
    callId: "incoming", peerAccountId: "peer", direction: "incoming", phase: "ringing",
    video: true, startedAtMs: 1, connectedAtMs: null, peerRinging: false,
  } } });
  expect(read()?.kind).toBe("scoped");
  const call = dm.getState().state.call!;
  dm.setState({ state: { ...dm.getState().state, call: { ...call, phase: "connecting" } } });
  expect(read()?.kind).toBe("dm");
  dm.setState({ state: { ...dm.getState().state, call: null } });
  expect(read()?.kind).toBe("scoped");
  voice.setState({ voice: null });
  dm.setState({ state: { ...dm.getState().state, call } });
  expect(read()?.kind).toBe("dm");
});

it("does not treat a ringing DM as a held call", () => {
  const voice = createScopedVoiceStore(), dm = createDmCallStore();
  const ringing = { callId: "ring", peerAccountId: "peer", direction: "incoming" as const,
    phase: "ringing" as const, video: false, startedAtMs: 1, connectedAtMs: null, peerRinging: false };
  dm.setState({ state: { ...dm.getState().state, call: ringing } });
  expect(activeCallOwner(voice.getState(), dm.getState())?.kind).toBe("dm");
  expect(heldCallOwner(activeCallOwner(voice.getState(), dm.getState()))).toBeNull();
  dm.setState({ state: { ...dm.getState().state, call: { ...ringing, phase: "connecting" } } });
  expect(heldCallOwner(activeCallOwner(voice.getState(), dm.getState()))?.kind).toBe("dm");
});
