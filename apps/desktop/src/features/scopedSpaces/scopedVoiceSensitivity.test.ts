import { describe, expect, it, vi } from "vitest";

import type { ScopedVoiceState } from "../../bridge/scopedVoiceBridge";

import { DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE } from "./scopedVoiceKeyBinding";
import {
  createScopedVoiceSensitivitySender,
  createScopedVoiceSensitivityStore,
} from "./scopedVoiceSensitivity";
import { createScopedVoiceStore } from "./scopedVoiceStore";

function stateOf(inputSensitivity: number): ScopedVoiceState {
  return {
    channel: null,
    mediaActive: false,
    mediaError: null,
    deviceState: null,
    pushToTalk: false,
    transmitHeld: false,
    inputDeviceId: null,
    outputDeviceId: null,
    aiNoiseSuppression: true,
    systemEcho: null,
    inputSensitivity,
    call: { forwarded: false, relayingFor: 0, notice: null },
  };
}

function deferred<Value>() {
  let resolve!: (value: Value) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<Value>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

async function flush() {
  await new Promise((resolve) => setTimeout(resolve, 0));
}

function harness() {
  const state = createScopedVoiceSensitivityStore();
  const voice = createScopedVoiceStore();
  voice.getState().activateAccount("acc-1", DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE);
  const answers: Array<ReturnType<typeof deferred<ScopedVoiceState>>> = [];
  const send = vi.fn((_percent: number, _commit: boolean) => {
    const answer = deferred<ScopedVoiceState>();
    answers.push(answer);
    return answer.promise;
  });
  const refresh = vi.fn().mockResolvedValue(undefined);
  const sender = createScopedVoiceSensitivitySender({ state, voice, send, refresh });
  return { state, voice, send, refresh, sender, answers };
}

describe("the sensitivity sender", () => {
  it("shows the value at once, sends it, and follows the backend's answer", async () => {
    const { state, voice, send, sender, answers } = harness();
    sender.set(40, false);
    expect(state.getState().intent).toBe(40);
    expect(send).toHaveBeenCalledWith(40, false);

    answers[0]?.resolve(stateOf(40));
    await flush();
    expect(state.getState().intent).toBeNull();
    expect(voice.getState().voice?.inputSensitivity).toBe(40);
  });

  it("rounds and clamps what it sends to 0..=100", () => {
    const { send, sender, state } = harness();
    sender.set(150.4, true);
    expect(send).toHaveBeenLastCalledWith(100, true);
    expect(state.getState().intent).toBe(100);
    sender.set(-3, true);
    expect(state.getState().intent).toBe(0);
  });

  it("sends one request at a time and keeps only the newest of those that wait", async () => {
    const { send, sender, answers } = harness();
    sender.set(10, false);
    sender.set(20, false);
    sender.set(30, false);
    expect(send).toHaveBeenCalledTimes(1);

    answers[0]?.resolve(stateOf(10));
    await flush();
    expect(send).toHaveBeenCalledTimes(2);
    expect(send).toHaveBeenLastCalledWith(30, false);
    answers[1]?.resolve(stateOf(30));
    await flush();
    expect(send).toHaveBeenCalledTimes(2);
  });

  it("always sends the release, and never replaces it with a value of the drag", async () => {
    const { send, sender, answers } = harness();
    sender.set(10, false);
    sender.set(45, true);
    sender.set(50, false);
    answers[0]?.resolve(stateOf(10));
    await flush();
    expect(send).toHaveBeenLastCalledWith(50, true);
  });

  it("does not let a slower answer pull the slider back while it is still being moved", async () => {
    const { state, voice, sender, answers } = harness();
    sender.set(10, false);
    sender.set(30, false);
    answers[0]?.resolve(stateOf(10));
    await flush();
    // The answer to the old value landed in the voice state, but the hand is at 30.
    expect(voice.getState().voice?.inputSensitivity).toBe(10);
    expect(state.getState().intent).toBe(30);

    answers[1]?.resolve(stateOf(30));
    await flush();
    expect(state.getState().intent).toBeNull();
    expect(voice.getState().voice?.inputSensitivity).toBe(30);
  });

  it("says why a change was refused, reads the backend's state again and lets the slider fall back", async () => {
    const { state, voice, refresh, sender, answers } = harness();
    sender.set(60, true);
    answers[0]?.reject({ code: "scoped_storage_unavailable" });
    await flush();
    expect(state.getState().errorCode).toBe("scoped_storage_unavailable");
    expect(state.getState().intent).toBeNull();
    expect(refresh).toHaveBeenCalledWith(voice);
  });

  it("does not read the state while a newer change is still to be sent", async () => {
    const { state, refresh, send, sender, answers } = harness();
    sender.set(60, false);
    sender.set(70, false);
    answers[0]?.reject({ code: "scoped_rejected" });
    await flush();
    expect(refresh).not.toHaveBeenCalled();
    expect(send).toHaveBeenLastCalledWith(70, false);
    expect(state.getState().intent).toBe(70);
    answers[1]?.resolve(stateOf(70));
    await flush();
    expect(state.getState().intent).toBeNull();
    expect(refresh).not.toHaveBeenCalled();
  });

  it("forgets the reason when the person moves the slider again, and when a kept change succeeds", async () => {
    const { state, sender, answers } = harness();
    sender.set(60, true);
    answers[0]?.reject({ code: "scoped_storage_unavailable" });
    await flush();
    expect(state.getState().errorCode).toBe("scoped_storage_unavailable");

    sender.set(50, false);
    expect(state.getState().errorCode).toBeNull();
    answers[1]?.resolve(stateOf(50));
    await flush();

    sender.set(55, true);
    answers[2]?.reject({ code: "scoped_storage_unavailable" });
    await flush();
    expect(state.getState().errorCode).toBe("scoped_storage_unavailable");
    sender.set(45, true);
    answers[3]?.resolve(stateOf(45));
    await flush();
    expect(state.getState().errorCode).toBeNull();
  });

  it("lets another account's change go while the old account's request is still out", async () => {
    const { state, voice, send, sender, answers } = harness();
    sender.set(60, true);
    voice.getState().activateAccount("acc-2", DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE);
    sender.set(20, false);
    expect(send).toHaveBeenCalledTimes(2);

    // The old request ending leaves the new account's slider where its hand put it.
    answers[0]?.resolve(stateOf(60));
    await flush();
    expect(state.getState().intent).toBe(20);
    expect(voice.getState().voice).toBeNull();
    answers[1]?.resolve(stateOf(20));
    await flush();
    expect(state.getState().intent).toBeNull();
    expect(voice.getState().voice?.inputSensitivity).toBe(20);
  });

  it("lands nothing for an account that is no longer the active one", async () => {
    const { state, voice, refresh, send, sender, answers } = harness();
    sender.set(60, true);
    voice.getState().activateAccount("acc-2", DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE);
    answers[0]?.resolve(stateOf(60));
    await flush();
    expect(voice.getState().voice).toBeNull();
    expect(state.getState().intent).toBeNull();

    sender.set(20, true);
    answers[1]?.reject({ code: "scoped_rejected" });
    voice.getState().activateAccount("acc-3", DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE);
    await flush();
    expect(state.getState().errorCode).toBeNull();
    expect(refresh).not.toHaveBeenCalled();
    expect(send).toHaveBeenCalledTimes(2);
  });

  it("lands nothing for an earlier activation of the same account (A, B, A)", async () => {
    const { state, voice, refresh, send, sender, answers } = harness();
    sender.set(60, true);
    voice.getState().activateAccount("acc-2", DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE);
    voice.getState().activateAccount("acc-1", DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE);
    sender.set(20, false);
    expect(send).toHaveBeenCalledTimes(2);

    answers[0]?.reject({ code: "scoped_stale_binding" });
    await flush();
    expect(state.getState().intent).toBe(20);
    expect(state.getState().errorCode).toBeNull();
    expect(refresh).not.toHaveBeenCalled();
    answers[1]?.resolve(stateOf(20));
    await flush();
    expect(state.getState().intent).toBeNull();
    expect(voice.getState().voice?.inputSensitivity).toBe(20);
  });
});
