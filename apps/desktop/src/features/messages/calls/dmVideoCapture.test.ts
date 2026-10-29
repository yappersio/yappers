import { expect, it, vi } from "vitest";

import { IDLE_DM_CALL_STATE } from "./dmCallModel";
import { createDmCallStore } from "./dmCallStore";
import { startDmVideoCapture } from "./useDmVideoIntent";

it("releases the observer on call end or teardown while permission is pending", async () => {
  for (const exit of ["call end", "teardown"]) {
    const store = createDmCallStore();
    store.getState().activateAccount("a".repeat(64));
    const state = { ...IDLE_DM_CALL_STATE, mediaActive: true, owner: {
      accountId: "a".repeat(64), localDeviceId: "b".repeat(64),
      localDeviceGeneration: 1, callSession: "1",
    }, call: {
      callId: "c".repeat(32), peerAccountId: "d".repeat(64), video: true,
      direction: "outgoing" as const, phase: "in_call" as const,
      startedAtMs: 1, connectedAtMs: 2, peerRinging: false,
    } };
    store.setState({ state, videoIntent: { callId: state.call.callId, consumed: false } });
    const released = vi.fn(), subscribe = store.subscribe;
    vi.spyOn(store, "subscribe").mockImplementation((listener) => {
      const unsubscribe = subscribe(listener);
      return () => { released(); unsubscribe(); };
    });
    let allow!: (granted: boolean) => void;
    const permission = new Promise<boolean>((resolve) => { allow = resolve; });
    const start = vi.fn((_current: () => boolean) => permission), stop = vi.fn(async () => {});
    const dispose = startDmVideoCapture(store, true, start, stop)!;
    const current = start.mock.calls[0]![0];
    store.setState({ state: { ...state, muted: true, call: { ...state.call } } });
    expect(current()).toBe(true);
    expect(released).not.toHaveBeenCalled();
    if (exit === "call end") store.setState({ state: IDLE_DM_CALL_STATE });
    else dispose();
    expect(released).toHaveBeenCalledTimes(1);
    expect(stop).toHaveBeenCalledTimes(1);
    expect(current()).toBe(false);
    allow(false);
    await permission;
    dispose();
    expect(released).toHaveBeenCalledTimes(1);
    expect(stop).toHaveBeenCalledTimes(1);
  }
});
