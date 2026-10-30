import type { MobileAudioState } from "../bridge/mobileAudioBridge";

interface Snapshot {
  state: MobileAudioState | null;
  busy: boolean;
  failure: "read" | "route" | null;
  localSpeaking: boolean;
  result: number;
}
interface Dependencies {
  read(): Promise<MobileAudioState>;
  speaker(on: boolean, session: number): Promise<MobileAudioState>;
  visible(): boolean;
  onVisibility(changed: () => void): () => void;
  every(tick: () => void): () => void;
  later(tick: () => void): () => void;
}

/** One native session's readback, route switch and speech hold; no optimistic audio state. */
export function createMobileAudioOwner(live: boolean, deps: Dependencies) {
  let value: Snapshot = {
    state: null, busy: false, failure: null, localSpeaking: false, result: 0,
  };
  let disposed = false, reading = false, ticket = 0, epoch = 0;
  let wanted: boolean | null = null;
  let baseline: { session: number; counter: number } | null = null;
  let held: object | null = null;
  let releaseHold: (() => void) | null = null;
  const listeners = new Set<() => void>();
  const put = (patch: Partial<Snapshot>) => {
    value = { ...value, ...patch };
    for (const listener of listeners) listener();
  };
  const reset = () => {
    releaseHold?.(); releaseHold = null; held = null; baseline = null;
    put({ localSpeaking: false });
  };
  function take(state: MobileAudioState) {
    if (wanted === state.speaker) wanted = null;
    put({ state, failure: wanted === null ? null : value.failure });
    if (!live || !deps.visible() || !state.active || !state.captureActive || state.muted ||
      state.sessionKey === null || state.speechActivity === null) { reset(); return; }
    const previous = baseline;
    baseline = { session: state.sessionKey, counter: state.speechActivity };
    if (!previous || previous.session !== baseline.session || previous.counter > baseline.counter) {
      releaseHold?.(); releaseHold = null; held = null; put({ localSpeaking: false });
    } else if (previous.counter < baseline.counter) {
      releaseHold?.(); put({ localSpeaking: true });
      const token = {}; held = token;
      releaseHold = deps.later(() => {
        if (held !== token) return;
        held = null; releaseHold = null; put({ localSpeaking: false });
      });
    }
  }
  async function refresh() {
    if (disposed || reading || value.busy || !deps.visible()) return;
    reading = true;
    const mine = ++ticket, generation = epoch;
    try {
      const state = await deps.read();
      if (!disposed && mine === ticket) take(state);
    } catch {
      if (!disposed && mine === ticket) { reset(); put({ failure: "read" }); }
    } finally { if (generation === epoch) reading = false; }
  }
  async function perform(action: () => Promise<MobileAudioState>, failure: "read" | "route") {
    const generation = epoch;
    ++ticket; put({ busy: true });
    try {
      const result = await action();
      if (!disposed && generation === epoch) {
        take(result);
        if (wanted !== null) put({ failure: "route" });
      }
    } catch { if (!disposed && generation === epoch) put({ failure }); }
    finally {
      if (!disposed && generation === epoch) put({ busy: false, result: value.result + 1 });
    }
  }
  function toggle() {
    const state = value.state;
    if (disposed || !live || value.busy || !state?.active || !state.supported ||
      state.sessionKey === null) return Promise.resolve();
    const session = state.sessionKey;
    wanted = !state.speaker;
    return perform(() => deps.speaker(!state.speaker, session), "route");
  }
  function recover(retry: () => Promise<void>) {
    if (disposed || value.busy) return Promise.resolve();
    wanted = null;
    return perform(async () => { await retry(); return deps.read(); }, "read");
  }
  return {
    getSnapshot: () => value,
    subscribe(listener: () => void) {
      listeners.add(listener); return () => { listeners.delete(listener); };
    },
    refresh, toggle, recover,
    start() {
      disposed = false; ++epoch; ++ticket; reading = false; wanted = null;
      put({ state: null, busy: false, failure: null, localSpeaking: false, result: 0 });
      const visibility = deps.onVisibility(() => { ++ticket; reset(); void refresh(); });
      const polling = live ? deps.every(() => void refresh()) : () => {};
      void refresh();
      return () => { disposed = true; ++epoch; ++ticket; polling(); visibility(); reset(); };
    },
  };
}

export function mobileCallAudio(audio: Snapshot, live: boolean, canonicalMuted: boolean) {
  const native = live ? audio.state : null;
  const muted = native?.active ? native.muted : canonicalMuted;
  const flagsDisabled = live && (audio.busy || audio.failure === "read" || native === null ||
    (native.supported && (!native.active || native.muted !== canonicalMuted)));
  const notice = audio.failure !== null ? audio.failure === "route" ? "route" : "capture" :
    native?.error || (native?.active && !native.captureActive && !muted &&
      !native.idleMuted && !flagsDisabled)
      ? "capture" : native?.idleMuted ? "idle"
        : native?.bluetoothPermissionNeeded ? "bluetooth" : null;
  return { muted, flagsDisabled, notice };
}
