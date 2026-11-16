// DM voice calls for the scoped preview backend (`docs/design/dm-calls.md`): the eight `dm_call_*`
// commands (`src/bridge/dmCallsBridge.ts`) and the four events, over one call state that the
// commands really change. A friend answers as `FRIEND_ANSWERS` says (fixtures/dm-calls.mjs): the
// call rings after a moment, then they answer, decline, are busy, cannot be reached, or say
// nothing until the 45 seconds are over. A hang-up answers with the call still up and ends it a
// moment later, as the backend's call task does. The one-call rule reads this device's voice
// channel (`scoped-voice.mjs` refuses a join while a call holds the slot). A scenario starts in a
// call or a ring (`world.dmCall.script`); `controls.ring(personKey)` rings the device by hand.
// While a call runs, `tick()` moves a scripted speaking set on (`dm-call-speaking`), the friend's
// speaking ring coming and going, this device's own while it is not muted.

import {
  ANSWER_AFTER_MS,
  DECLINE_AFTER_MS,
  FRIEND_ANSWERS,
  RINGING_AFTER_MS,
  callId,
} from "./fixtures/dm-calls.mjs";
import { accountId } from "./ids.mjs";
import { refuse } from "./scoped-context.mjs";

export const DM_CALL_INCOMING_EVENT = "dm-call-incoming";
export const DM_CALL_CHANGED_EVENT = "dm-call-changed";
export const DM_CALL_ENDED_EVENT = "dm-call-ended";
export const DM_CALL_SPEAKING_EVENT = "dm-call-speaking";

/** Who speaks in a running call, frame by frame: the friend, this device, both or nobody. */
const SPEAKING_FRAMES = [["peer"], ["peer"], ["self", "peer"], [], ["self"], ["peer"], []];

/** How long a call rings before its caller gives up, and how much longer a callee device waits. */
const RING_TIMEOUT_MS = 45_000;
const CALLEE_GRACE_MS = 5_000;
/** How long a hang-up takes to end the call after it answered. */
const HANG_UP_SETTLE_MS = 60;
/** How long an accepted call takes to connect. */
const CONNECT_AFTER_MS = 800;

/** The friend whose account id this is, by fixture key. */
function friendKeyOf(peerAccountId) {
  return Object.keys(FRIEND_ANSWERS).find((key) => accountId(key) === peerAccountId) ?? null;
}

export function dmCallBackend(context) {
  const script = context.world.dmCall ?? null;
  const log = script === null ? [] : structuredClone(script.log);
  const state = { call: null, mediaActive: false, mediaError: null, muted: false, deafened: false,
    permissionPending: false, permissionDenied: false };
  let started = 0;
  const owner = () => ({ accountId: context.localAccountId(), localDeviceId: context.localDeviceId(),
    localDeviceGeneration: context.world.snapshot.account.deviceGeneration, callSession: "1" });
  function checkOwner(args, target = false) {
    const expected = owner();
    if (Object.keys(expected).some((key) => args.owner?.[key] !== expected[key]) ||
      (target && args.callId !== state.call?.callId)) refuse("dm_call_state_changed");
  }

  function view() {
    return {
      owner: owner(),
      call: state.call === null ? null : { ...state.call },
      cameraOnAccept: state.call?.direction === "incoming" && state.cameraOnAccept === true,
      permissionPending: state.permissionPending,
      permissionDenied: state.permissionDenied,
      mediaActive: state.mediaActive,
      mediaError: state.mediaError,
      deviceState: state.mediaActive ? "ready" : null,
      muted: state.muted,
      deafened: state.deafened,
    };
  }

  const changed = () => context.emit(DM_CALL_CHANGED_EVENT, view());

  let speaking = { callId: null, speakers: [] };
  let speakingFrame = 0;
  /** Who speaks in the current call: nobody in a set of a call that is over. */
  const speakers = () =>
    speaking.callId === (state.call?.callId ?? null)
      ? speaking
      : { callId: state.call?.callId ?? null, speakers: [] };
  function setSpeaking(next) {
    if (JSON.stringify(next) === JSON.stringify(speaking)) return;
    speaking = next;
    context.emit(DM_CALL_SPEAKING_EVENT, structuredClone(next));
  }

  /** Whether the call holds this device's one-call slot: everything but an unanswered ring. */
  function holdsSlot() {
    return (
      state.call !== null && !(state.call.direction === "incoming" && state.call.phase === "ringing")
    );
  }
  context.dmCallHoldsSlot = holdsSlot;
  /** The friend this device is in a running call with (a share needs one), else `null`. */
  context.dmCallInCall = () => (state.call?.phase === "in_call" ? state.call.peerAccountId : null);
  context.dmCallAudio = () => state.call === null ? null : {
    key: state.call.callId, active: state.mediaActive, muted: state.muted,
  };

  /** Runs `step` after `delayMs`, when call `id` is still the current one. */
  function during(id, delayMs, step) {
    context.later(() => {
      if (state.call?.callId === id) step();
    }, delayMs);
  }

  function record(call, outcome) {
    const now = Date.now();
    const entry = {
      callId: call.callId,
      peerAccountId: call.peerAccountId,
      video: call.video === true,
      direction: call.direction,
      outcome,
      startedAtMs: call.startedAtMs,
      connectedAtMs: call.connectedAtMs,
      endedAtMs: now,
      durationMs: call.connectedAtMs === null ? 0 : now - call.connectedAtMs,
    };
    log.push(entry);
    context.emit(DM_CALL_ENDED_EVENT, { owner: owner(), entry: structuredClone(entry), reason: null });
  }

  function end(outcome) {
    const call = state.call;
    if (call === null) return;
    record(call, outcome);
    state.call = null;
    Object.assign(state, { mediaActive: false, mediaError: null, muted: false, deafened: false,
      permissionPending: false, permissionDenied: false });
    changed();
  }

  function connect(call) {
    call.phase = "in_call";
    call.connectedAtMs = Date.now();
    changed();
  }

  /** The friend's scripted answer to a call this device made. */
  function friendAnswers(call) {
    const answer = FRIEND_ANSWERS[friendKeyOf(call.peerAccountId)] ?? "answers";
    const id = call.callId;
    if (answer === "unavailable") {
      during(id, 300, () => end("unavailable"));
      return;
    }
    during(id, RINGING_AFTER_MS, () => {
      call.peerRinging = true;
      changed();
    });
    if (answer === "answers") during(id, ANSWER_AFTER_MS, () => connect(call));
    else if (answer === "declines") during(id, DECLINE_AFTER_MS, () => end("declined"));
    else if (answer === "busy") during(id, DECLINE_AFTER_MS, () => end("busy"));
    else during(id, RING_TIMEOUT_MS, () => end("no_answer"));
  }

  function startCall(direction, peerAccountId, phase) {
    started += 1;
    state.call = {
      callId: callId(`${script?.script ?? "call"}:${started}`),
      peerAccountId,
      video: script?.video === true,
      direction,
      phase,
      startedAtMs: Date.now(),
      connectedAtMs: null,
      peerRinging: false,
    };
    return state.call;
  }

  /** A friend rings this device; busy while a call or a ring is up, as the backend answers. */
  function ring(personKey) {
    const peerAccountId = accountId(personKey);
    if (state.call !== null) {
      const now = Date.now();
      record(
        {
          callId: callId(`busy:${++started}`),
          peerAccountId,
          direction: "incoming",
          startedAtMs: now,
          connectedAtMs: null,
        },
        "busy",
      );
      return;
    }
    const call = startCall("incoming", peerAccountId, "ringing");
    context.emit(DM_CALL_INCOMING_EVENT, {
      owner: owner(),
      callId: call.callId,
      peerAccountId,
      ringingSinceMs: call.startedAtMs,
      video: call.video,
    });
    changed();
    during(call.callId, RING_TIMEOUT_MS + CALLEE_GRACE_MS, () => end("missed"));
  }

  // A scenario starts in a call or a ring.
  if (script?.script === "incoming") {
    const call = startCall("incoming", accountId(script.peerKey), "ringing");
    during(call.callId, RING_TIMEOUT_MS + CALLEE_GRACE_MS, () => end("missed"));
  } else if (script?.script === "ringing-out") {
    const call = startCall("outgoing", accountId(script.peerKey), "ringing");
    call.peerRinging = true;
    state.mediaActive = true;
    during(call.callId, RING_TIMEOUT_MS, () => end("no_answer"));
  } else if (script?.script === "in-call") {
    const call = startCall("outgoing", accountId(script.peerKey), "in_call");
    call.startedAtMs = Date.now() - 4 * 60_000 - 5_000;
    call.connectedAtMs = Date.now() - 4 * 60_000;
    state.mediaActive = true;
  } else if (script?.script === "native-permission") {
    // The lock screen answered; the devices wait for the webview's permission step (#187).
    startCall("incoming", accountId(script.peerKey), "connecting");
    state.permissionPending = true;
  } else if (script?.script === "native-permission-denied") {
    // The step was refused: the call runs, muted, and its card says why.
    const call = startCall("incoming", accountId(script.peerKey), "in_call");
    call.startedAtMs = Date.now() - 4 * 60_000 - 5_000;
    call.connectedAtMs = Date.now() - 4 * 60_000;
    state.muted = true;
    state.permissionDenied = true;
  }

  const commands = {
    dm_call_start(args) {
      checkOwner(args);
      if (state.call !== null || context.state.voice.channel !== null) refuse("already_in_call");
      if (context.offline) refuse("dm_call_network_unavailable");
      const contacts = context.world.snapshot?.account?.contacts ?? [];
      const accepted = contacts.some(
        (contact) => contact.accountId === args.peerAccountId && contact.state === "accepted",
      );
      if (!accepted || args.peerAccountId === context.localAccountId()) {
        refuse("dm_call_not_a_contact");
      }
      const call = startCall("outgoing", args.peerAccountId, "ringing");
      call.video = args.video === true;
      state.mediaActive = true;
      friendAnswers(call);
      changed();
      return { state: view(), initiation: { owner: owner(), callId: call.callId } };
    },
    dm_call_accept(args) {
      checkOwner(args, true);
      state.cameraOnAccept = args.video === true;
      const call = state.call;
      if (call?.callId !== args.callId || call.direction !== "incoming" || call.phase !== "ringing") {
        refuse("dm_call_unknown");
      }
      if (context.state.voice.channel !== null) refuse("already_in_call");
      call.phase = "connecting";
      state.mediaActive = true;
      during(call.callId, CONNECT_AFTER_MS, () => connect(call));
      changed();
      return view();
    },
    dm_call_accept_permission(args) {
      checkOwner(args, true);
      if (!state.permissionPending) refuse("dm_call_state_changed");
      state.permissionPending = false;
      state.permissionDenied = args.granted !== true;
      if (args.granted === true) {
        state.mediaActive = true;
        state.cameraOnAccept = args.camera === true;
      } else {
        state.muted = true;
      }
      changed();
      return view();
    },
    dm_call_decline(args) {
      checkOwner(args, true);
      const call = state.call;
      if (call?.callId !== args.callId || call.direction !== "incoming" || call.phase !== "ringing") {
        refuse("dm_call_unknown");
      }
      during(call.callId, HANG_UP_SETTLE_MS, () => end("declined"));
      return view();
    },
    dm_call_hang_up(args) {
      checkOwner(args, true);
      const call = state.call;
      if (call !== null) {
        const outcome =
          call.phase === "in_call"
            ? "completed"
            : call.direction === "incoming" && call.phase === "ringing"
              ? "declined"
              : "cancelled";
        during(call.callId, HANG_UP_SETTLE_MS, () => end(outcome));
      }
      return view();
    },
    dm_call_set_flags(args) {
      checkOwner(args, true);
      if (!holdsSlot()) refuse("dm_call_not_in_call");
      state.muted = args.muted;
      state.deafened = args.deafened;
      changed();
      return view();
    },
    dm_call_state() {
      return view();
    },
    dm_call_speakers() {
      return speakers();
    },
    dm_call_log(args) {
      return { entries: structuredClone(log.filter((entry) => entry.peerAccountId === args.peerAccountId)) };
    },
  };

  /** Moves the scripted speaking set one frame on while a call runs. */
  function tick() {
    const call = state.call;
    if (call?.phase !== "in_call") {
      setSpeaking({ callId: call?.callId ?? null, speakers: [] });
      return;
    }
    const frame = SPEAKING_FRAMES[speakingFrame % SPEAKING_FRAMES.length];
    speakingFrame += 1;
    setSpeaking({
      callId: call.callId,
      speakers: frame
        .filter((who) => who === "peer" || !state.muted)
        .map((who) => ({
          accountId: who === "self" ? context.localAccountId() : call.peerAccountId,
        })),
    });
  }

  return { commands, tick, controls: { ring } };
}
