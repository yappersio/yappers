import { describe, expect, it, vi } from "vitest";

import {
  DEFAULT_NOTIFICATION_PREFERENCES,
  type NotificationPreferences,
} from "../../../app/notifications/notificationPreferences";
import type { OsNotifier } from "../../../app/notifications/osNotifier";
import type {
  DmCall,
  DmCallIncoming,
  DmCallLogEntry,
  DmCallEnded,
  DmCallOutcome,
  DmCallState,
  DmCallStartResponse,
} from "../../../bridge/dmCallsBridge";
import { dmCallStart } from "../../../bridge/dmCallsBridge";
import { uiSound } from "../../../app/sounds/uiSounds";
import { enCatalog } from "../../../i18n/catalogs/en";

import type { DmCallRinger } from "./dmCallAlerts";
import { createDmCallLogStore, loadDmCallLog } from "./dmCallLogStore";
import { IDLE_DM_CALL_STATE, type DmCallStage } from "./dmCallModel";
import { createDmCallOwner, type DmCallOwnerDependencies } from "./dmCallOwner";
import { createDmCallStore } from "./dmCallStore";
import { startDmCall, type DmCallActionDeps } from "./dmCallActions";

vi.mock("../../../app/sounds/uiSounds", () => ({ uiSound: vi.fn() }));

vi.mock("../../../bridge/dmCallsBridge", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../../bridge/dmCallsBridge")>()),
  dmCallLog: vi.fn(async () => ({ entries: [] })),
  dmCallStart: vi.fn(),
}));

const PEER = "a".repeat(64);
const CALL_ID = "c".repeat(32);
const OWNER = { accountId: "acc-1", localDeviceId: "b".repeat(64), localDeviceGeneration: 1, callSession: "1" };

function call(overrides: Partial<DmCall> = {}): DmCall {
  return {
    callId: CALL_ID,
    peerAccountId: PEER,
    video: false,
    direction: "incoming",
    phase: "ringing",
    startedAtMs: 1_000,
    connectedAtMs: null,
    peerRinging: false,
    ...overrides,
  };
}

function state(overrides: Partial<DmCall> | null): DmCallState {
  return { ...IDLE_DM_CALL_STATE, owner: OWNER, call: overrides === null ? null : call(overrides) };
}

function ended(
  outcome: DmCallOutcome,
  direction: "incoming" | "outgoing",
  overrides: Partial<DmCallLogEntry> = {},
): DmCallEnded {
  return { owner: OWNER, reason: null, entry: {
    callId: CALL_ID,
    peerAccountId: PEER,
    video: false,
    direction,
    outcome,
    startedAtMs: 1_000,
    connectedAtMs: null,
    endedAtMs: 2_000,
    durationMs: 0,
    ...overrides,
  } };
}

function harness(
  options: { attended?: boolean; preferences?: Partial<NotificationPreferences> } = {},
) {
  const store = createDmCallStore();
  const logStore = createDmCallLogStore();
  const handlers: {
    changed?: (value: DmCallState) => void;
    incoming?: (ring: DmCallIncoming) => void;
    ended?: (entry: DmCallEnded) => void;
  } = {};
  const removed = { changed: 0, incoming: 0, ended: 0, shown: 0 };
  const stages: (DmCallStage | null)[] = [];
  let shown: () => void = () => {};
  const ringer: DmCallRinger = {
    follow: (stage) => void stages.push(stage),
    stop: () => void stages.push(null),
  };
  const notifier = { show: vi.fn() } satisfies OsNotifier;
  const notices: { tone: string; title: string; dedupeKey: string }[] = [];
  const refresh = vi.fn(async () => {});
  const crossed = vi.fn();
  const preferences = { ...DEFAULT_NOTIFICATION_PREFERENCES, ...options.preferences };
  const dependencies: DmCallOwnerDependencies = {
    store,
    logStore,
    listenChanged: async (on) => {
      handlers.changed = on;
      return () => void (removed.changed += 1);
    },
    listenIncoming: async (on) => {
      handlers.incoming = on;
      return () => void (removed.incoming += 1);
    },
    listenEnded: async (on) => {
      handlers.ended = on;
      return () => void (removed.ended += 1);
    },
    refresh,
    ringer,
    crossed,
    notifier,
    preferences: () => preferences,
    attended: () => options.attended ?? false,
    messages: () => enCatalog,
    peerName: () => "Aiko",
    notify: (notice) => notices.push(notice),
    onShown: (handler) => {
      shown = handler;
      return () => void (removed.shown += 1);
    },
  };
  return {
    owner: createDmCallOwner(dependencies),
    store,
    logStore,
    handlers,
    removed,
    stages,
    notifier,
    notices,
    refresh,
    crossed,
    showWindow: () => shown(),
    /** Lets the listener subscriptions settle. */
    settle: () => new Promise<void>((resolve) => setTimeout(resolve, 0)),
  };
}

describe("two friends who call each other at once", () => {
  const outgoing = { callId: CALL_ID, direction: "outgoing", phase: "ringing", video: true } as const;
  const arriving = { callId: "d".repeat(32), direction: "incoming", phase: "ringing", video: true } as const;

  it("answers the ring that took this device's own call's place", async () => {
    const h = harness();
    h.owner.start("acc-1");
    await h.settle();
    h.handlers.changed?.(state(outgoing));
    h.handlers.changed?.(state(arriving));
    expect(h.crossed).toHaveBeenCalledTimes(1);
    expect(h.crossed).toHaveBeenCalledWith({ callId: arriving.callId, video: true });
  });

  it("only rings for anyone else, and after this device's own call ended", async () => {
    const h = harness();
    h.owner.start("acc-1");
    await h.settle();
    h.handlers.changed?.(state(outgoing));
    h.handlers.changed?.(state({ ...arriving, peerAccountId: "e".repeat(64) }));
    h.handlers.changed?.(state(outgoing));
    h.handlers.changed?.({ ...state(outgoing), call: null });
    h.handlers.changed?.(state(arriving));
    expect(h.crossed).not.toHaveBeenCalled();
  });
});

describe("starting and stopping", () => {
  it("activates the stores, listens to the three events and reads the state once they stand", async () => {
    const h = harness();
    h.owner.start("acc-1");

    expect(h.store.getState().accountId).toBe("acc-1");
    expect(h.logStore.getState().accountId).toBe("acc-1");
    expect(h.refresh).not.toHaveBeenCalled();
    await h.settle();
    expect(h.refresh).toHaveBeenCalledTimes(1);
    expect(Object.keys(h.handlers).sort()).toEqual(["changed", "ended", "incoming"]);
  });

  it("lets go of everything on stop, and hears nothing after it", async () => {
    const h = harness();
    h.owner.start("acc-1");
    await h.settle();
    h.store.getState().applyState(1, state({ phase: "in_call", connectedAtMs: 5 }));

    h.owner.stop();

    expect(h.removed).toEqual({ changed: 1, incoming: 1, ended: 1, shown: 1 });
    expect(h.store.getState().accountId).toBeNull();
    expect(h.store.getState().state).toBe(IDLE_DM_CALL_STATE);
    expect(h.stages.at(-1)).toBeNull();

    h.handlers.changed?.(state({ direction: "outgoing" }));
    h.handlers.incoming?.({ owner: OWNER, callId: CALL_ID, peerAccountId: PEER, video: false,
      ringingSinceMs: 1 });
    h.handlers.changed?.(state({}));
    h.handlers.ended?.(ended("missed", "incoming"));
    h.showWindow();
    expect(h.store.getState().state).toBe(IDLE_DM_CALL_STATE);
    expect(h.notifier.show).not.toHaveBeenCalled();
    expect(h.notices).toEqual([]);
  });

  it("drops a subscription that settles after the owner moved on", async () => {
    const h = harness();
    h.owner.start("acc-1");
    h.owner.start("acc-2");
    await h.settle();
    // The first run's three listeners were let go of as soon as they stood; the second's stay.
    expect(h.removed).toEqual({ changed: 1, incoming: 1, ended: 1, shown: 1 });
    expect(h.store.getState().accountId).toBe("acc-2");
    expect(h.refresh).toHaveBeenCalledTimes(1);
  });
});

describe("what the events do", () => {
  it("shows a ring, follows it to a call and clears the panel when the call ends", async () => {
    const h = harness();
    h.owner.start("acc-1");
    await h.settle();

    h.handlers.changed?.(state({ direction: "incoming", phase: "ringing" }));
    expect(h.store.getState().state.call?.direction).toBe("incoming");
    h.handlers.changed?.(state({ direction: "incoming", phase: "connecting" }));
    h.handlers.changed?.(state({ direction: "incoming", phase: "in_call", connectedAtMs: 9 }));
    // The link drops: the backend reports the end, and no panel stays behind.
    h.handlers.changed?.({ ...IDLE_DM_CALL_STATE, owner: OWNER });

    expect(h.store.getState().state.call).toBeNull();
    expect(h.stages.slice(-5)).toEqual([null, "incoming", "connecting", "in_call", null]);
  });

  it("keeps the newest state when the events arrive in a burst", async () => {
    const h = harness();
    h.owner.start("acc-1");
    await h.settle();

    h.handlers.changed?.(state({ direction: "outgoing", phase: "ringing" }));
    h.handlers.changed?.(state({ direction: "outgoing", phase: "in_call", connectedAtMs: 3 }));

    expect(h.store.getState().state.call?.phase).toBe("in_call");
  });

  it("reads the state again when the window is shown, in case an event was missed", async () => {
    const h = harness();
    h.owner.start("acc-1");
    await h.settle();

    h.showWindow();

    expect(h.refresh).toHaveBeenCalledTimes(2);
  });
});

describe("the system notification of a ring", () => {
  const ring: DmCallIncoming = { owner: OWNER, callId: CALL_ID, peerAccountId: PEER, video: false,
    ringingSinceMs: 5 };

  it("names the caller when the window is unseen", async () => {
    const h = harness({ attended: false });
    h.owner.start("acc-1");
    await h.settle();

    h.handlers.incoming?.(ring);

    expect(h.notifier.show).toHaveBeenCalledWith({
      title: "Incoming call from Aiko",
      body: enCatalog.calls.notificationBody,
    });
  });

  it("says only that a call comes in when message content is hidden", async () => {
    const h = harness({ attended: false, preferences: { showContent: false } });
    h.owner.start("acc-1");
    await h.settle();

    h.handlers.incoming?.(ring);

    expect(h.notifier.show).toHaveBeenCalledWith({
      title: "Incoming call",
      body: enCatalog.calls.notificationBody,
    });
  });

  it.each([
    ["the window is in view", { attended: true }],
    ["Do Not Disturb is on", { preferences: { doNotDisturb: true } }],
    ["desktop notifications are off", { preferences: { desktop: false } }],
  ])("raises none when %s", async (_, options) => {
    const h = harness(options);
    h.owner.start("acc-1");
    await h.settle();

    h.handlers.incoming?.(ring);

    expect(h.notifier.show).not.toHaveBeenCalled();
  });
});

describe("a call that ended", () => {
  it("correlates a real start action's early end with its later receipt without a join sound", async () => {
    const h = harness(); h.owner.start("acc-1"); await h.settle();
    h.handlers.changed?.({ ...IDLE_DM_CALL_STATE, owner: OWNER }); await loadDmCallLog(h.logStore, PEER);
    vi.mocked(uiSound).mockClear();
    let answer!: (response: DmCallStartResponse) => void;
    let asked = false;
    vi.mocked(dmCallStart).mockImplementationOnce(() => new Promise((resolve) => {
      asked = true;
      answer = resolve;
    }));
    const deps: DmCallActionDeps = { arbiter: { run: async (_intent, _voice, act) => ({ status: "done", value: await act() }) },
      voice: { read: () => null, busy: () => false, subscribe: () => () => {}, leave: async () => true },
      messages: () => enCatalog, notify: vi.fn(),
      permissions: async ({ video }) => ({ microphone: true, camera: video }) };
    const starting = startDmCall(h.store, PEER, false, deps);
    // The permission step runs first (#187); the native start is what must be in flight here.
    await vi.waitFor(() => expect(asked).toBe(true));
    const event = { ...ended("unavailable", "outgoing"), reason: "authority_changed" as const };
    h.handlers.ended?.(event); expect(h.notices).toHaveLength(0);
    answer({ state: { ...IDLE_DM_CALL_STATE, owner: OWNER }, initiation: { owner: OWNER, callId: CALL_ID } });
    await starting; h.handlers.ended?.(event);
    expect(h.notices).toHaveLength(1); expect(h.notices[0]!.title).toBe(enCatalog.calls.authorizationEnded.authority_changed);
    expect(h.logStore.getState().peers[PEER]).toHaveLength(1);
    expect(vi.mocked(uiSound).mock.calls.map((call) => call[0])).not.toContain("callJoin");
    expect(deps.notify).not.toHaveBeenCalled();
  });
  it.each(["account", "lock"])("drops a delayed initiation and its buffered reason across %s ABA", async (boundary) => {
    const h = harness(); h.owner.start("acc-1"); await h.settle();
    h.handlers.changed?.({ ...IDLE_DM_CALL_STATE, owner: OWNER }); vi.mocked(uiSound).mockClear();
    let answer!: (response: DmCallStartResponse) => void;
    let asked = false;
    vi.mocked(dmCallStart).mockImplementationOnce(() => new Promise((resolve) => {
      asked = true;
      answer = resolve;
    }));
    const deps: DmCallActionDeps = { arbiter: { run: async (_intent, _voice, act) => ({ status: "done", value: await act() }) },
      voice: { read: () => null, busy: () => false, subscribe: () => () => {}, leave: async () => true },
      messages: () => enCatalog, notify: vi.fn(),
      permissions: async ({ video }) => ({ microphone: true, camera: video }) };
    const starting = startDmCall(h.store, PEER, false, deps);
    // The permission step runs first (#187); the native start is what must be in flight here.
    await vi.waitFor(() => expect(asked).toBe(true));
    h.handlers.ended?.({ ...ended("failed", "outgoing"), reason: "contact_ended" });
    if (boundary === "account") { h.owner.start("acc-2"); h.owner.start("acc-1"); }
    else { h.owner.start("acc-1", { current: () => true, accepts: () => true, locked: true }); h.owner.start("acc-1"); }
    h.store.getState().begin("accept");
    answer({ state: { ...IDLE_DM_CALL_STATE, owner: OWNER }, initiation: { owner: OWNER, callId: CALL_ID } });
    await starting;
    expect(h.notices).toHaveLength(0); expect(h.store.getState().pending).toBe("accept");
    expect(h.store.getState().initiated).toBeNull();
    expect(vi.mocked(uiSound).mock.calls.map((call) => call[0])).not.toContain("callJoin");
  });
  it("prefers one transient reason, preserves log shape, and leaves a newer call intact", async () => {
    const h = harness(); h.owner.start("acc-1"); await h.settle();
    await loadDmCallLog(h.logStore, PEER); h.handlers.changed?.(state({}));
    h.handlers.changed?.({ ...state({ callId: "e".repeat(32) }), owner: { ...OWNER, callSession: "2" } });
    const event = { ...ended("failed", "outgoing"), reason: "blocked_locally" as const };
    h.handlers.ended?.(event); h.handlers.ended?.(event);
    expect(h.notices).toHaveLength(1); expect(h.notices[0]!.title).toBe(enCatalog.calls.authorizationEnded.blocked_locally);
    expect(h.store.getState().state.call?.callId).toBe("e".repeat(32));
    expect(h.logStore.getState().peers[PEER]?.[0]).not.toHaveProperty("reason");
  });
  it("names the callee who needs to update when no device could take the call", async () => {
    const h = harness(); h.owner.start("acc-1"); await h.settle();
    await loadDmCallLog(h.logStore, PEER); h.handlers.changed?.(state({}));
    h.handlers.ended?.({ ...ended("unavailable", "outgoing"), reason: "peer_needs_update" });
    expect(h.notices).toHaveLength(1);
    expect(h.notices[0]!.title).toBe("Aiko needs to update Yappers for this.");
    expect(h.logStore.getState().peers[PEER]?.[0]?.outcome).toBe("unavailable");
  });
  it("rejects an untracked reason after same-account ABA and an untracked busy event", async () => {
    const h = harness(); h.owner.start("acc-1"); await h.settle(); h.handlers.changed?.(state({}));
    const oldEnded = h.handlers.ended!;
    h.owner.start("acc-2"); h.owner.start("acc-1"); await h.settle();
    const event = { ...ended("failed", "outgoing"), reason: "authority_changed" as const };
    oldEnded(event); h.handlers.ended?.(event); h.handlers.ended?.(ended("busy", "incoming"));
    expect(h.notices).toHaveLength(0);
  });
  it("an expired device/lock owner neither announces nor hangs up calls", async () => {
    const h = harness(); let live = true;
    h.owner.start("acc-1", { current: () => live, accepts: (owner) => owner.localDeviceGeneration === 1 });
    await h.settle(); h.handlers.changed?.(state({})); live = false;
    h.handlers.ended?.({ ...ended("failed", "outgoing"), reason: "contact_ended" });
    expect(h.notices).toHaveLength(0); expect(h.store.getState().state.call?.callId).toBe(CALL_ID);
  });
  it("preserves anonymous active-call controls through a lock epoch and hides incoming names/reason toasts", async () => {
    const h = harness(); h.owner.start("acc-1"); await h.settle();
    h.handlers.changed?.(state({ phase: "in_call", connectedAtMs: 9 }));
    h.owner.start("acc-1", { current: () => true, accepts: () => true, locked: true });
    expect(h.store.getState().state.call?.phase).toBe("in_call");
    await h.settle();
    h.handlers.incoming?.({ owner: OWNER, callId: CALL_ID, peerAccountId: PEER, video: false,
      ringingSinceMs: 5 });
    expect(h.notifier.show).toHaveBeenLastCalledWith({ title: enCatalog.calls.notificationTitleHidden, body: enCatalog.calls.notificationBody });
    h.handlers.ended?.({ ...ended("failed", "incoming"), reason: "authority_changed" });
    expect(h.notices).toHaveLength(0);
  });
  it("keeps the mute from before deafening through lock and unlock, and drops it with the account", async () => {
    const h = harness(); h.owner.start("acc-1"); await h.settle();
    h.handlers.changed?.({ ...state({ phase: "in_call", connectedAtMs: 9 }), muted: true, deafened: true });
    h.store.getState().setMutedBeforeDeafen(true);
    h.owner.start("acc-1", { current: () => true, accepts: () => true, locked: true });
    expect(h.store.getState().mutedBeforeDeafen).toBe(true);
    h.owner.start("acc-1");
    expect(h.store.getState().mutedBeforeDeafen).toBe(true);
    expect(h.store.getState().state.deafened).toBe(true);
    h.owner.start("acc-2");
    expect(h.store.getState().mutedBeforeDeafen).toBe(false);
  });
  it("adds its line to the conversation's log once that log is held", async () => {
    const h = harness();
    h.owner.start("acc-1");
    await h.settle();
    await loadDmCallLog(h.logStore, PEER);

    h.handlers.changed?.(state({}));
    h.handlers.ended?.(ended("completed", "outgoing", { durationMs: 724_000 }));

    expect(h.logStore.getState().peers[PEER]).toHaveLength(1);
  });

  it("tells a quiet notice that a caller found this device busy (row: B calls during a call)", async () => {
    const h = harness();
    h.owner.start("acc-1");
    await h.settle();
    await loadDmCallLog(h.logStore, PEER);

    // In a call with someone else; the busy ring itself never becomes the current call.
    h.handlers.changed?.(state({ callId: "e".repeat(32), peerAccountId: "f".repeat(64), phase: "in_call", connectedAtMs: 5 }));
    h.handlers.ended?.(ended("busy", "incoming"));
    h.handlers.ended?.(ended("busy", "incoming"));

    expect(h.notices).toEqual([
      {
        tone: "info",
        title: "Aiko called while you were in a call",
        dedupeKey: `dm-call:${CALL_ID}`,
      },
    ]);
    expect(h.logStore.getState().peers[PEER]).toHaveLength(1);
    expect(h.store.getState().state.call?.callId).toBe("e".repeat(32));
  });

  it.each<[DmCallOutcome, "incoming" | "outgoing", string, string]>([
    ["no_answer", "outgoing", "info", "Aiko didn't answer"],
    ["declined", "outgoing", "info", "Aiko declined the call"],
    ["busy", "outgoing", "info", "Aiko is in another call"],
    ["unavailable", "outgoing", "info", "Aiko can't be reached right now"],
    ["failed", "outgoing", "warning", "The call with Aiko ended unexpectedly"],
    ["failed", "incoming", "warning", "The call with Aiko ended unexpectedly"],
    ["missed", "incoming", "info", "Missed call from Aiko"],
    ["answered_elsewhere", "incoming", "info", "Call handled on another device"],
  ])("tells %s (%s) as a %s notice", async (outcome, direction, tone, title) => {
    const h = harness();
    h.owner.start("acc-1");
    await h.settle();

    h.handlers.changed?.(state({}));
    h.handlers.ended?.(ended(outcome, direction));

    expect(h.notices).toEqual([{ tone, title, dedupeKey: `dm-call:${CALL_ID}` }]);
  });

  it.each<[DmCallOutcome, "incoming" | "outgoing"]>([
    ["completed", "outgoing"],
    ["completed", "incoming"],
    ["cancelled", "outgoing"],
    ["declined", "incoming"],
  ])("tells nothing of a call that %s (%s): the person ended it, or saw it end", async (outcome, direction) => {
    const h = harness();
    h.owner.start("acc-1");
    await h.settle();

    h.handlers.changed?.(state({}));
    h.handlers.ended?.(ended(outcome, direction));

    expect(h.notices).toEqual([]);
  });
});
