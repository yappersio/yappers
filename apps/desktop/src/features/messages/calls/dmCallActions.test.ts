import { beforeEach, describe, expect, it, vi } from "vitest";

import { uiSound } from "../../../app/sounds/uiSounds";
import {
  dmCallAccept,
  dmCallAcceptPermission,
  dmCallDecline,
  dmCallHangUp,
  dmCallSetFlags,
  dmCallStart,
  dmCallState,
  type DmCall,
  type DmCallState,
  type DmCallStartResponse,
} from "../../../bridge/dmCallsBridge";
import { enCatalog } from "../../../i18n/catalogs/en";
import type { ScopedVoiceState } from "../../../bridge/scopedVoiceBridge";
import {
  createCallArbiter,
  type ArbiterResult,
  type CallArbiter,
  type CallIntent,
  type VoiceSide,
} from "../../calls/callArbiter";
import type { CallPermissionProbe } from "../../calls/callPermissions";

import {
  acceptDmCall,
  cancelStartingDmCall,
  declineDmCall,
  hangUpDmCall,
  refreshDmCallState,
  resolveNativeCallPermission,
  startDmCall,
  toggleDmCallFlag,
  type DmCallActionDeps,
} from "./dmCallActions";
import { IDLE_DM_CALL_STATE } from "./dmCallModel";
import { createDmCallStore, nextDmCallGeneration } from "./dmCallStore";

vi.mock("../../../app/sounds/uiSounds", () => ({ uiSound: vi.fn() }));

vi.mock("../../../bridge/dmCallsBridge", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../../bridge/dmCallsBridge")>()),
  dmCallAccept: vi.fn(),
  dmCallAcceptPermission: vi.fn(),
  dmCallDecline: vi.fn(),
  dmCallHangUp: vi.fn(),
  dmCallSetFlags: vi.fn(),
  dmCallStart: vi.fn(),
  dmCallState: vi.fn(),
}));

const ACCOUNT_ID = "acc-1";
const OWNER = { accountId: ACCOUNT_ID, localDeviceId: "b".repeat(64), localDeviceGeneration: 1, callSession: "1" };
const PEER = "a".repeat(64);
const CALL_ID = "c".repeat(32);

function call(overrides: Partial<DmCall> = {}): DmCall {
  return {
    callId: CALL_ID,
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
  return { ...IDLE_DM_CALL_STATE, owner: OWNER, call: call(), ...overrides };
}
const started = (state: DmCallState): DmCallStartResponse => ({ state,
  initiation: { owner: OWNER, callId: state.call?.callId ?? CALL_ID } });

const IN_CALL = call({ phase: "in_call", connectedAtMs: 2_000 });
const RING = call({ direction: "incoming" });

function activeStore(initial: DmCallState = IDLE_DM_CALL_STATE) {
  const store = createDmCallStore();
  store.getState().activateAccount(ACCOUNT_ID);
  store.getState().applyState(nextDmCallGeneration(), { ...initial, owner: initial.owner ?? OWNER });
  return store;
}

const NO_VOICE: VoiceSide = {
  read: () => null,
  busy: () => false,
  subscribe: () => () => {},
  leave: async () => true,
};

/** An arbiter that runs the action at once and remembers the intent, or answers `result`. */
function passThrough(result?: ArbiterResult<never>) {
  const intents: CallIntent[] = [];
  const arbiter: CallArbiter = {
    async run<T>(intent: CallIntent, _voice: VoiceSide, act: () => Promise<T>) {
      intents.push(intent);
      if (result !== undefined) return result as ArbiterResult<T>;
      return { status: "done", value: await act() };
    },
  };
  return { arbiter, intents };
}

/** Every permission granted, as a system that never asks would answer. */
const GRANTED: CallPermissionProbe = async ({ video }) => ({ microphone: true, camera: video });

function deps(
  arbiter: CallArbiter = passThrough().arbiter,
  permissions: CallPermissionProbe = GRANTED,
) {
  const notices: { tone: string; title: string; action?: { label: string } }[] = [];
  const value: DmCallActionDeps = {
    arbiter,
    voice: NO_VOICE,
    messages: () => enCatalog,
    notify: (notice) => notices.push(notice),
    permissions,
  };
  return { deps: value, notices };
}

beforeEach(() => {
  for (const command of [
    dmCallAccept,
    dmCallAcceptPermission,
    dmCallDecline,
    dmCallHangUp,
    dmCallSetFlags,
    dmCallStart,
    dmCallState,
  ]) {
    vi.mocked(command).mockReset();
  }
});

describe("DM command activation ownership", () => {
  it("resolves an initially unknown owner before mutation and drops the continuation on ABA", async () => {
    const store = createDmCallStore(); store.getState().activateAccount(ACCOUNT_ID);
    let resolve!: (state: DmCallState) => void;
    vi.mocked(dmCallState).mockImplementation(() => new Promise((yes) => { resolve = yes; }));
    const pending = startDmCall(store, PEER, false, deps().deps);
    expect(dmCallStart).not.toHaveBeenCalled();
    store.getState().activateAccount("other"); store.getState().activateAccount(ACCOUNT_ID);
    resolve({ ...IDLE_DM_CALL_STATE, owner: OWNER }); await pending;
    expect(dmCallStart).not.toHaveBeenCalled();
  });
  it("uses a fresh idle owner for start and reports genuinely missing transport", async () => {
    const store = createDmCallStore(); store.getState().activateAccount(ACCOUNT_ID);
    vi.mocked(dmCallState).mockResolvedValue({ ...IDLE_DM_CALL_STATE, owner: OWNER });
    vi.mocked(dmCallStart).mockResolvedValue(started(state()));
    await startDmCall(store, PEER, false, deps().deps);
    expect(dmCallStart).toHaveBeenCalledWith(PEER, OWNER, false);
    store.getState().activateAccount(ACCOUNT_ID); vi.mocked(dmCallState).mockResolvedValue(IDLE_DM_CALL_STATE);
    const context = deps(); await startDmCall(store, PEER, false, context.deps);
    expect(context.notices[0]!.title).toBe(enCatalog.calls.errorMessage("dm_call_network_unavailable"));
  });
  it.each(["start", "accept"])("does not invoke native %s after a deferred arbiter crosses an ownership ABA", async (kind) => {
    const store = activeStore(state({ call: RING }));
    let proceed!: () => void;
    const gate = new Promise<void>((resolve) => { proceed = resolve; });
    const arbiter: CallArbiter = { async run(_intent, _voice, act) {
      await gate; return { status: "done", value: await act() };
    } };
    const run = kind === "start" ? startDmCall(store, PEER, false,
      deps(arbiter).deps) : acceptDmCall(store, CALL_ID, false, deps(arbiter).deps);
    store.getState().activateAccount("other"); store.getState().activateAccount(ACCOUNT_ID);
    proceed(); await run;
    expect(dmCallStart).not.toHaveBeenCalled(); expect(dmCallAccept).not.toHaveBeenCalled();
  });
  it.each(["success", "error"])("drops an old %s after A-B-A without clearing new pending", async (kind) => {
    const store = activeStore(); const context = deps();
    let resolve!: (state: DmCallStartResponse) => void, reject!: (error: unknown) => void;
    vi.mocked(dmCallStart).mockImplementationOnce(() => new Promise((yes, no) => { resolve = yes; reject = no; }));
    const old = startDmCall(store, PEER, false, context.deps);
    // The permission step runs first (#187); the native start is what must be in flight here.
    await vi.waitFor(() => expect(dmCallStart).toHaveBeenCalledTimes(1));
    store.getState().activateAccount("other"); store.getState().activateAccount(ACCOUNT_ID);
    store.getState().begin("accept");
    if (kind === "success") resolve(started(state())); else reject({ code: "dm_call_unavailable" });
    await old;
    expect(store.getState().pending).toBe("accept"); expect(store.getState().state.call).toBeNull();
    expect(context.notices).toHaveLength(0);
  });
  it("drops a late refresh after same-account reactivation and a foreign-device response", async () => {
    const store = activeStore(); let resolve!: (state: DmCallState) => void;
    vi.mocked(dmCallState).mockImplementationOnce(() => new Promise((yes) => { resolve = yes; }));
    const old = refreshDmCallState(store); store.getState().activateAccount(ACCOUNT_ID);
    resolve(state()); await old; expect(store.getState().state.call).toBeNull();
    store.getState().activateAccount(ACCOUNT_ID, () => true, (owner) => owner.localDeviceGeneration === 2);
    vi.mocked(dmCallState).mockResolvedValue(state({ owner: { accountId: ACCOUNT_ID, localDeviceId: "b".repeat(64), localDeviceGeneration: 1, callSession: "1" } }));
    await refreshDmCallState(store); expect(store.getState().state.call).toBeNull();
  });
});

describe("startDmCall", () => {
  it("starts a video call through the same arbiter with the video hint", async () => {
    const store = activeStore();
    vi.mocked(dmCallStart).mockResolvedValue(started(state({ call: call({ video: true }) })));
    await startDmCall(store, PEER, true, deps().deps);
    expect(dmCallStart).toHaveBeenCalledWith(PEER, OWNER, true);
    expect(store.getState().state.call?.video).toBe(true);
  });

  it("asks for the microphone and the camera before it rings", async () => {
    const store = activeStore();
    const order: string[] = [];
    const permissions: CallPermissionProbe = async ({ video, onStep }) => {
      order.push("microphone");
      onStep("microphone");
      if (video) order.push("camera");
      onStep(video ? "camera" : null);
      return { microphone: true, camera: video };
    };
    vi.mocked(dmCallStart).mockImplementation(async () => {
      order.push("ring");
      return started(state({ call: call({ video: true }) }));
    });

    await startDmCall(store, PEER, true, deps(undefined, permissions).deps);

    expect(order).toEqual(["microphone", "camera", "ring"]);
    expect(dmCallStart).toHaveBeenCalledWith(PEER, OWNER, true);
  });

  it("rings nobody when the microphone is refused", async () => {
    const store = activeStore();
    const refused: CallPermissionProbe = async () => ({ microphone: false, camera: false });

    await startDmCall(store, PEER, false, deps(undefined, refused).deps);

    expect(dmCallStart).not.toHaveBeenCalled();
    expect(store.getState().state.call).toBeNull();
    expect(store.getState().outgoing).toBeNull();
    expect(store.getState().allow).toBeNull();
  });

  it("rings a voice call when the camera is refused", async () => {
    const store = activeStore();
    const noCamera: CallPermissionProbe = async () => ({ microphone: true, camera: false });
    vi.mocked(dmCallStart).mockResolvedValue(started(state()));

    await startDmCall(store, PEER, true, deps(undefined, noCamera).deps);

    expect(dmCallStart).toHaveBeenCalledWith(PEER, OWNER, false);
  });

  it("starts the call through the arbiter and lands the answered state", async () => {
    const store = activeStore();
    const { arbiter, intents } = passThrough();
    vi.mocked(dmCallStart).mockResolvedValue(started(state()));

    const starting = startDmCall(store, PEER, false, deps(arbiter).deps);
    expect(store.getState().pending).toBe("start");
    await starting;

    expect(intents).toEqual([{ kind: "startDm", peerAccountId: PEER }]);
    expect(dmCallStart).toHaveBeenCalledWith(PEER, OWNER, false);
    expect(store.getState().state.call?.peerAccountId).toBe(PEER);
    expect(store.getState().pending).toBeNull();
  });

  it("says it is calling the friend while the start is on its way, and stops saying it after", async () => {
    const store = activeStore();
    let answer: (value: DmCallStartResponse) => void = () => {};
    vi.mocked(dmCallStart).mockReturnValue(new Promise((resolve) => { answer = resolve; }));

    const starting = startDmCall(store, PEER, false, deps().deps);
    await vi.waitFor(() => expect(store.getState().outgoing).toEqual({ peerAccountId: PEER, cancelled: false }));
    answer(started(state()));
    await starting;

    expect(store.getState().outgoing).toBeNull();
    expect(dmCallHangUp).not.toHaveBeenCalled();
  });

  it("hangs up the call it made when Cancel was pressed before the start's answer", async () => {
    const store = activeStore();
    let answer: (value: DmCallStartResponse) => void = () => {};
    vi.mocked(dmCallStart).mockReturnValue(new Promise((resolve) => { answer = resolve; }));
    vi.mocked(dmCallHangUp).mockResolvedValue(IDLE_DM_CALL_STATE);

    const starting = startDmCall(store, PEER, false, deps().deps);
    await vi.waitFor(() => expect(store.getState().outgoing).not.toBeNull());
    cancelStartingDmCall(store);
    expect(store.getState().outgoing?.cancelled).toBe(true);
    answer(started(state()));
    await starting;

    expect(dmCallHangUp).toHaveBeenCalledWith(CALL_ID, OWNER);
    expect(store.getState().state.call).toBeNull();
    expect(store.getState().outgoing).toBeNull();
  });

  it("starts one call for a double click: the second press meets the command in flight", async () => {
    const store = activeStore();
    let answer: (value: DmCallStartResponse) => void = () => {};
    vi.mocked(dmCallStart).mockReturnValue(new Promise((resolve) => (answer = resolve)));

    const first = startDmCall(store, PEER, false, deps().deps);
    const second = startDmCall(store, PEER, false, deps().deps);
    answer(started(state()));
    await Promise.all([first, second]);

    expect(dmCallStart).toHaveBeenCalledTimes(1);
  });

  it("leaves the state alone when the person declines the arbiter's question", async () => {
    const store = activeStore();
    const before = store.getState().state;
    const { deps: value, notices } = deps(passThrough({ status: "cancelled" }).arbiter);

    await startDmCall(store, PEER, false, value);

    expect(dmCallStart).not.toHaveBeenCalled();
    expect(store.getState().state).toBe(before);
    expect(store.getState().pending).toBeNull();
    expect(notices).toEqual([]);
  });

  it("tells a refusal in a notice and frees the controls", async () => {
    const store = activeStore();
    const before = store.getState().state;
    vi.mocked(dmCallStart).mockRejectedValue({ code: "dm_call_not_a_contact" });
    const { deps: value, notices } = deps();

    await startDmCall(store, PEER, false, value);

    expect(notices).toEqual([
      { tone: "warning", title: enCatalog.calls.errorMessage("dm_call_not_a_contact") },
    ]);
    expect(store.getState().pending).toBeNull();
    expect(store.getState().state).toBe(before);
  });

  it("answers the friend's own ring when both call at once", async () => {
    const store = activeStore();
    vi.mocked(dmCallStart).mockRejectedValue({ code: "already_in_call" });
    vi.mocked(dmCallState).mockResolvedValue(state({ call: RING }));
    vi.mocked(dmCallAccept).mockResolvedValue(state({ call: { ...IN_CALL, direction: "incoming" } }));
    const { deps: value, notices } = deps();

    await startDmCall(store, PEER, false, value);

    expect(dmCallAccept).toHaveBeenCalledWith(CALL_ID, OWNER, false);
    expect(notices).toEqual([]);
    expect(store.getState().state.call?.phase).toBe("in_call");
  });

  it("answers the ring already showing when its caller is called", async () => {
    const store = activeStore(state({ call: RING }));
    vi.mocked(dmCallAccept).mockResolvedValue(state({ call: { ...IN_CALL, direction: "incoming" } }));
    const { arbiter } = passThrough({ status: "noop" });
    // Only the start finds the ring in the way; the accept goes through.
    const { arbiter: accepts } = passThrough();
    const { deps: value } = deps({ run: (intent, voice, act, current) =>
      (intent.kind === "startDm" ? arbiter : accepts).run(intent, voice, act, current) });

    await startDmCall(store, PEER, false, value);

    expect(dmCallStart).not.toHaveBeenCalled();
    expect(dmCallAccept).toHaveBeenCalledTimes(1);
  });

  it("still tells that another call is in the way", async () => {
    const store = activeStore();
    vi.mocked(dmCallStart).mockRejectedValue({ code: "already_in_call" });
    vi.mocked(dmCallState).mockResolvedValue(state({ call: { ...RING, peerAccountId: "d".repeat(64) } }));
    const { deps: value, notices } = deps();

    await startDmCall(store, PEER, false, value);

    expect(dmCallAccept).not.toHaveBeenCalled();
    expect(notices).toEqual([{ tone: "warning", title: enCatalog.calls.errorMessage("already_in_call") }]);
  });

  it("does not answer a crossing ring once Cancel was pressed or the microphone was refused", async () => {
    const store = activeStore();
    vi.mocked(dmCallStart).mockImplementation(async () => {
      cancelStartingDmCall(store);
      throw { code: "already_in_call" };
    });
    vi.mocked(dmCallState).mockResolvedValue(state({ call: RING }));
    await startDmCall(store, PEER, false, deps().deps);
    expect(dmCallAccept).not.toHaveBeenCalled();

    const refused = activeStore();
    await startDmCall(refused, PEER, false,
      deps(undefined, async () => ({ microphone: false, camera: false })).deps);
    expect(dmCallAccept).not.toHaveBeenCalled();
  });

  it("shows the declined try-later refusal and keeps the call button usable", async () => {
    const store = activeStore();
    vi.mocked(dmCallStart).mockRejectedValue({ code: "dm_call_declined_try_later" });
    const { deps: value, notices } = deps();

    await startDmCall(store, PEER, false, value);

    expect(notices).toEqual([{ tone: "warning", title: "Declined. Try again later." }]);
    expect(store.getState().pending).toBeNull();
    expect(store.getState().state.call).toBeNull();
  });

  it("does not start a call without an account", async () => {
    const store = createDmCallStore();
    await startDmCall(store, PEER, false, deps().deps);
    expect(dmCallStart).not.toHaveBeenCalled();
  });

  it("drops an answer that lands after the account changed", async () => {
    const store = activeStore();
    let answer: (value: DmCallStartResponse) => void = () => {};
    vi.mocked(dmCallStart).mockReturnValue(new Promise((resolve) => (answer = resolve)));

    const starting = startDmCall(store, PEER, false, deps().deps);
    store.getState().activateAccount("acc-2");
    answer(started(state()));
    await starting;

    expect(store.getState().state).toBe(IDLE_DM_CALL_STATE);
    expect(store.getState().accountId).toBe("acc-2");
  });

  it("asks before it leaves a voice channel, on the real arbiter, and starts after the leave", async () => {
    const store = activeStore();
    const order: string[] = [];
    // A voice state as far as the arbiter reads it: the channel, and no more.
    let voice: ScopedVoiceState | null = {
      channel: {
        spaceId: "1".repeat(64),
        channelId: "2".repeat(64),
        muted: false,
        deafened: false,
      },
      mediaActive: true,
      mediaError: null,
      call: { forwarded: false, relayingFor: 0, notice: null },
    } as ScopedVoiceState;
    const voiceSide: VoiceSide = {
      read: () => voice,
      busy: () => false,
      subscribe: () => () => {},
      async leave() {
        order.push("leave");
        voice = null;
        return true;
      },
    };
    const questions: string[] = [];
    const arbiter = createCallArbiter({
      dm: {
        read: () => store.getState().state,
        subscribe: store.subscribe,
        hangUp: async () => {},
      },
      share: {
        sharing: () => false,
        picking: () => false,
        subscribe: () => () => {},
        stop: async () => {},
      },
      names: { peer: () => "Aiko", channel: () => "Lounge" },
      messages: () => enCatalog,
      notify: () => {},
      async confirm(request) {
        questions.push(request.title);
        const result = await request.action?.(new AbortController().signal);
        return { status: "confirmed", value: result?.ok === true ? result.value : undefined };
      },
    });
    vi.mocked(dmCallStart).mockImplementation(async () => {
      order.push("start");
      return started(state());
    });

    await startDmCall(store, PEER, false, { ...deps(arbiter).deps, arbiter, voice: voiceSide });

    expect(questions).toEqual(["Leave Lounge and call Aiko?"]);
    expect(order).toEqual(["leave", "start"]);
    expect(store.getState().state.call?.peerAccountId).toBe(PEER);
  });
});

describe("acceptDmCall", () => {
  it("acknowledges video disclosed by the accept surface", async () => {
    const ring = { ...RING, video: true };
    const store = activeStore(state({ call: ring }));
    vi.mocked(dmCallAccept).mockResolvedValue(state({
      call: { ...ring, phase: "connecting" }, cameraOnAccept: true,
    }));
    await acceptDmCall(store, CALL_ID, true, deps().deps);
    expect(dmCallAccept).toHaveBeenCalledWith(CALL_ID, OWNER, true);
    expect(store.getState().state.cameraOnAccept).toBe(true);
  });

  it("asks before it joins the call's media", async () => {
    const store = activeStore(state({ call: { ...RING, video: true } }));
    const order: string[] = [];
    const permissions: CallPermissionProbe = async ({ video, onStep }) => {
      order.push("permission");
      onStep("microphone");
      onStep(video ? "camera" : null);
      return { microphone: true, camera: video };
    };
    vi.mocked(dmCallAccept).mockImplementation(async () => {
      order.push("accept");
      return state({ call: { ...RING, phase: "connecting" }, cameraOnAccept: true });
    });

    await acceptDmCall(store, CALL_ID, true, deps(undefined, permissions).deps);

    expect(order).toEqual(["permission", "accept"]);
    expect(dmCallAccept).toHaveBeenCalledWith(CALL_ID, OWNER, true);
  });

  it("does not accept when the microphone is refused", async () => {
    const store = activeStore(state({ call: RING }));
    const refused: CallPermissionProbe = async () => ({ microphone: false, camera: false });

    await acceptDmCall(store, CALL_ID, false, deps(undefined, refused).deps);

    expect(dmCallAccept).not.toHaveBeenCalled();
    expect(store.getState().state.call?.phase).toBe("ringing");
    expect(store.getState().allow).toBeNull();
  });

  it("accepts as a voice call when the camera is refused", async () => {
    const store = activeStore(state({ call: { ...RING, video: true } }));
    const noCamera: CallPermissionProbe = async () => ({ microphone: true, camera: false });
    vi.mocked(dmCallAccept).mockResolvedValue(state({ call: { ...RING, phase: "connecting" } }));

    await acceptDmCall(store, CALL_ID, true, deps(undefined, noCamera).deps);

    expect(dmCallAccept).toHaveBeenCalledWith(CALL_ID, OWNER, false);
  });

  it("accepts the ring through the arbiter and lands the state", async () => {
    const store = activeStore(state({ call: RING }));
    const { arbiter, intents } = passThrough();
    vi.mocked(dmCallAccept).mockResolvedValue(state({ call: { ...RING, phase: "connecting" } }));

    const accepting = acceptDmCall(store, CALL_ID, false, deps(arbiter).deps);
    expect(store.getState().pending).toBe("accept");
    await accepting;

    expect(intents).toEqual([{ kind: "acceptDm", callId: CALL_ID }]);
    expect(dmCallAccept).toHaveBeenCalledWith(CALL_ID, OWNER, false);
    expect(store.getState().state.call?.phase).toBe("connecting");
  });

  it("accepts once for a double click", async () => {
    const store = activeStore(state({ call: RING }));
    let answer: (value: DmCallState) => void = () => {};
    vi.mocked(dmCallAccept).mockReturnValue(new Promise((resolve) => (answer = resolve)));

    const first = acceptDmCall(store, CALL_ID, false, deps().deps);
    const second = acceptDmCall(store, CALL_ID, false, deps().deps);
    answer(state({ call: { ...RING, phase: "connecting" } }));
    await Promise.all([first, second]);

    expect(dmCallAccept).toHaveBeenCalledTimes(1);
  });

  it("tells a ring that ended, and leaves the state as the events say", async () => {
    const store = activeStore(state({ call: RING }));
    vi.mocked(dmCallAccept).mockRejectedValue({ code: "dm_call_unknown" });
    const { deps: value, notices } = deps();

    await acceptDmCall(store, CALL_ID, false, value);

    expect(notices).toEqual([
      { tone: "warning", title: enCatalog.calls.errorMessage("dm_call_unknown") },
    ]);
    expect(store.getState().pending).toBeNull();
  });
});

describe("resolveNativeCallPermission", () => {
  const WAITING = state({
    call: call({ direction: "incoming", phase: "connecting" }),
    permissionPending: true,
    mediaActive: false,
  });

  it("asks for the microphone before it opens a native answer's media", async () => {
    const store = activeStore(WAITING);
    const order: string[] = [];
    const permissions: CallPermissionProbe = async ({ onStep }) => {
      order.push("permission");
      onStep("microphone");
      return { microphone: true, camera: false };
    };
    vi.mocked(dmCallAcceptPermission).mockImplementation(async () => {
      order.push("open");
      return state({ call: call({ direction: "incoming", phase: "connecting" }), mediaActive: true });
    });

    await resolveNativeCallPermission(store, deps(undefined, permissions).deps);

    expect(order).toEqual(["permission", "open"]);
    expect(dmCallAcceptPermission).toHaveBeenCalledWith(CALL_ID, OWNER, true, false);
    expect(store.getState().state.mediaActive).toBe(true);
  });

  it("keeps a video answer's camera only when it was granted", async () => {
    const video = { ...WAITING, cameraOnAccept: true,
      call: call({ direction: "incoming", phase: "connecting", video: true }) };
    const store = activeStore(video);
    const noCamera: CallPermissionProbe = async ({ video: asks }) => {
      expect(asks).toBe(true);
      return { microphone: true, camera: false };
    };
    vi.mocked(dmCallAcceptPermission).mockResolvedValue(state({
      call: call({ direction: "incoming", phase: "connecting", video: true }),
      mediaActive: true,
    }));

    await resolveNativeCallPermission(store, deps(undefined, noCamera).deps);

    expect(dmCallAcceptPermission).toHaveBeenCalledWith(CALL_ID, OWNER, true, false);
  });

  it("opens a video answer's camera when both permissions were granted", async () => {
    const video = { ...WAITING, cameraOnAccept: true,
      call: call({ direction: "incoming", phase: "connecting", video: true }) };
    const store = activeStore(video);
    const granted: CallPermissionProbe = async () => ({ microphone: true, camera: true });
    vi.mocked(dmCallAcceptPermission).mockResolvedValue(state({
      call: call({ direction: "incoming", phase: "connecting", video: true }),
      mediaActive: true,
      cameraOnAccept: true,
    }));

    await resolveNativeCallPermission(store, deps(undefined, granted).deps);

    expect(dmCallAcceptPermission).toHaveBeenCalledWith(CALL_ID, OWNER, true, true);
    expect(store.getState().state.cameraOnAccept).toBe(true);
  });

  it("leaves the call connected muted when the microphone is refused", async () => {
    const store = activeStore(WAITING);
    const refused: CallPermissionProbe = async () => ({ microphone: false, camera: false });
    vi.mocked(dmCallAcceptPermission).mockResolvedValue(state({
      call: call({ direction: "incoming", phase: "connecting" }),
      permissionDenied: true,
      muted: true,
    }));

    await resolveNativeCallPermission(store, deps(undefined, refused).deps);

    expect(dmCallAcceptPermission).toHaveBeenCalledWith(CALL_ID, OWNER, false, false);
    expect(store.getState().state.muted).toBe(true);
    expect(store.getState().state.permissionDenied).toBe(true);
  });

  it("leaves a call whose own Answer already asked alone, and one with a command in flight", async () => {
    const answered = activeStore(state({
      call: call({ direction: "incoming", phase: "in_call", connectedAtMs: 2_000 }),
      mediaActive: true,
    }));
    await resolveNativeCallPermission(answered, deps().deps);

    const busy = activeStore(WAITING);
    busy.getState().begin("hangUp");
    await resolveNativeCallPermission(busy, deps().deps);

    expect(dmCallAcceptPermission).not.toHaveBeenCalled();
  });

  it("drops the step when the call is no longer the one that waited", async () => {
    const store = activeStore(WAITING);
    const permissions: CallPermissionProbe = async () => {
      store.getState().applyState(nextDmCallGeneration(), IDLE_DM_CALL_STATE);
      return { microphone: true, camera: false };
    };

    await resolveNativeCallPermission(store, deps(undefined, permissions).deps);

    expect(dmCallAcceptPermission).not.toHaveBeenCalled();
    expect(store.getState().pending).toBeNull();
  });
});

describe("declining, hanging up and the flags", () => {
  it("declines a ring and lands the idle state", async () => {
    const store = activeStore(state({ call: RING }));
    vi.mocked(dmCallDecline).mockResolvedValue(IDLE_DM_CALL_STATE);

    await declineDmCall(store, CALL_ID, deps().deps);

    expect(dmCallDecline).toHaveBeenCalledWith(CALL_ID, OWNER);
    expect(store.getState().state.call).toBeNull();
  });

  it("hangs up whatever the phase", async () => {
    const store = activeStore(state({ call: IN_CALL }));
    vi.mocked(dmCallHangUp).mockResolvedValue(IDLE_DM_CALL_STATE);

    const hangingUp = hangUpDmCall(store, deps().deps);
    expect(store.getState().pending).toBe("hangUp");
    await hangingUp;

    expect(store.getState().state.call).toBeNull();
    expect(store.getState().pending).toBeNull();
  });

  it("mutes and unmutes", async () => {
    const store = activeStore(state({ call: IN_CALL }));
    vi.mocked(dmCallSetFlags).mockResolvedValueOnce(state({ call: IN_CALL, muted: true }));
    await toggleDmCallFlag(store, "mute", deps().deps);
    expect(dmCallSetFlags).toHaveBeenLastCalledWith(CALL_ID, true, false, OWNER);
    expect(store.getState().state.muted).toBe(true);

    vi.mocked(dmCallSetFlags).mockResolvedValueOnce(state({ call: IN_CALL }));
    await toggleDmCallFlag(store, "mute", deps().deps);
    expect(dmCallSetFlags).toHaveBeenLastCalledWith(CALL_ID, false, false, OWNER);
  });

  it("deafens, which also mutes, and restores the mute the device had before", async () => {
    const store = activeStore(state({ call: IN_CALL, muted: false }));
    vi.mocked(dmCallSetFlags).mockResolvedValueOnce(
      state({ call: IN_CALL, muted: true, deafened: true }),
    );
    await toggleDmCallFlag(store, "deafen", deps().deps);
    expect(dmCallSetFlags).toHaveBeenLastCalledWith(CALL_ID, true, true, OWNER);

    vi.mocked(dmCallSetFlags).mockResolvedValueOnce(state({ call: IN_CALL }));
    await toggleDmCallFlag(store, "deafen", deps().deps);
    expect(dmCallSetFlags).toHaveBeenLastCalledWith(CALL_ID, false, false, OWNER);
  });

  it("changes no flag before the call has media, or while a command runs", async () => {
    const ringing = activeStore(state({ call: RING }));
    await toggleDmCallFlag(ringing, "mute", deps().deps);
    const idle = activeStore();
    await toggleDmCallFlag(idle, "mute", deps().deps);
    expect(dmCallSetFlags).not.toHaveBeenCalled();

    const busy = activeStore(state({ call: IN_CALL }));
    busy.getState().begin("hangUp");
    await toggleDmCallFlag(busy, "mute", deps().deps);
    expect(dmCallSetFlags).not.toHaveBeenCalled();
  });
});

describe("what reaches the store in what order", () => {
  it("keeps a newer event's state over the answer of a command asked before it", async () => {
    const store = activeStore(state({ call: IN_CALL }));
    let answer: (value: DmCallState) => void = () => {};
    vi.mocked(dmCallHangUp).mockReturnValue(new Promise((resolve) => (answer = resolve)));

    const hangingUp = hangUpDmCall(store, deps().deps);
    // The call ended and its event arrived before the command's own answer did.
    store.getState().applyState(nextDmCallGeneration(), IDLE_DM_CALL_STATE);
    answer(state({ call: IN_CALL }));
    await hangingUp;

    expect(store.getState().state.call).toBeNull();
  });

  it("reads the state again, and keeps the last state when the read fails", async () => {
    const store = activeStore();
    vi.mocked(dmCallState).mockResolvedValueOnce(state({ call: RING }));
    await refreshDmCallState(store);
    expect(store.getState().state.call?.direction).toBe("incoming");

    vi.mocked(dmCallState).mockRejectedValueOnce({ code: "backend_unavailable" });
    await refreshDmCallState(store);
    expect(store.getState().state.call?.direction).toBe("incoming");
  });

  it("drops a read that lands after the account changed", async () => {
    const store = activeStore();
    let answer: (value: DmCallState) => void = () => {};
    vi.mocked(dmCallState).mockReturnValue(new Promise((resolve) => (answer = resolve)));

    const reading = refreshDmCallState(store);
    store.getState().activateAccount("acc-2");
    answer(state({ call: RING }));
    await reading;

    expect(store.getState().state).toBe(IDLE_DM_CALL_STATE);
  });
});

describe("the interface sounds of DM calls", () => {
  const heard = () => vi.mocked(uiSound).mock.calls.map((call) => call[0]);

  beforeEach(() => {
    vi.mocked(uiSound).mockClear();
  });

  it("hears a call started or answered as a join, and a hang up as a leave", async () => {
    const store = activeStore();
    vi.mocked(dmCallStart).mockResolvedValue(started(state()));
    await startDmCall(store, PEER, false, deps().deps);
    vi.mocked(dmCallHangUp).mockResolvedValue(IDLE_DM_CALL_STATE);
    await hangUpDmCall(store, deps().deps);

    const ringing = activeStore(state({ call: RING }));
    vi.mocked(dmCallAccept).mockResolvedValue(state({ call: { ...RING, phase: "connecting" } }));
    await acceptDmCall(ringing, CALL_ID, false, deps().deps);
    expect(heard()).toEqual(["callJoin", "callLeave", "callJoin"]);
  });

  it("is silent for a ring declined, a question the person declined and a refused command", async () => {
    const ringing = activeStore(state({ call: RING }));
    vi.mocked(dmCallDecline).mockResolvedValue(IDLE_DM_CALL_STATE);
    await declineDmCall(ringing, CALL_ID, deps().deps);

    await startDmCall(activeStore(), PEER, false,
      deps(passThrough({ status: "cancelled" }).arbiter).deps);
    await acceptDmCall(activeStore(state({ call: RING })), CALL_ID, false,
      deps(passThrough({ status: "failed" }).arbiter).deps);

    vi.mocked(dmCallStart).mockRejectedValue({ code: "dm_call_not_a_contact" });
    await startDmCall(activeStore(), PEER, false, deps().deps);
    vi.mocked(dmCallHangUp).mockRejectedValue({ code: "dm_call_unknown" });
    await hangUpDmCall(activeStore(state({ call: IN_CALL })), deps().deps);
    expect(heard()).toEqual([]);
  });

  it("hears mute and deafen switched on and off", async () => {
    const store = activeStore(state({ call: IN_CALL }));
    vi.mocked(dmCallSetFlags).mockResolvedValueOnce(state({ call: IN_CALL, muted: true }));
    await toggleDmCallFlag(store, "mute", deps().deps);
    vi.mocked(dmCallSetFlags).mockResolvedValueOnce(state({ call: IN_CALL }));
    await toggleDmCallFlag(store, "mute", deps().deps);
    vi.mocked(dmCallSetFlags).mockResolvedValueOnce(state({ call: IN_CALL, muted: true, deafened: true }));
    await toggleDmCallFlag(store, "deafen", deps().deps);
    vi.mocked(dmCallSetFlags).mockResolvedValueOnce(state({ call: IN_CALL }));
    await toggleDmCallFlag(store, "deafen", deps().deps);
    expect(heard()).toEqual(["toggleOn", "toggleOff", "toggleOn", "toggleOff"]);
  });

  it("is silent for an answer that lands after the account changed, and for a state read", async () => {
    const store = activeStore();
    let answer: (value: DmCallStartResponse) => void = () => {};
    vi.mocked(dmCallStart).mockReturnValue(new Promise((resolve) => (answer = resolve)));
    const starting = startDmCall(store, PEER, false, deps().deps);
    store.getState().activateAccount("acc-2");
    answer(started(state()));
    await starting;
    // A call another device of the account started shows up by a read or an event: not heard.
    vi.mocked(dmCallState).mockResolvedValue(state({ call: IN_CALL }));
    await refreshDmCallState(store);
    expect(heard()).toEqual([]);
  });

  it("is silent for a toggle before the call has media, or that the backend refuses", async () => {
    await toggleDmCallFlag(activeStore(state({ call: RING })), "mute", deps().deps);
    vi.mocked(dmCallSetFlags).mockRejectedValue({ code: "dm_call_unknown" });
    await toggleDmCallFlag(activeStore(state({ call: IN_CALL })), "mute", deps().deps);
    expect(heard()).toEqual([]);
  });
});
