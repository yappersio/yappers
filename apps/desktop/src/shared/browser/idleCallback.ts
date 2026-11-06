// `requestIdleCallback` where the engine has none (macOS WKWebView, 0.0.1 test #54). Idle time is
// the rest of a frame after it was drawn: a frame's `requestAnimationFrame` time starts the
// frame, a message posted from there runs once the frame's own work is done, and the callbacks
// run while that frame has time left, never more than `MAX_SLICE_MS`. A callback that needs more
// asks again; one past its `timeout` runs with `didTimeout`. With no frames (a hidden window)
// the work runs in timer slices instead.

/** One frame at 60 Hz. */
const FRAME_MS = 1000 / 60;
/** The time a frame keeps for itself after its idle slice (input, the next frame's start). */
const FRAME_MARGIN_MS = 2;
/** The most idle time one slice hands out. */
const MAX_SLICE_MS = 12;
/** A hidden window's slice: no frame to protect, so a longer one, less often. */
const HIDDEN_SLICE_MS = 40;
const HIDDEN_DELAY_MS = 50;

export interface IdleEnvironment {
  now(): number;
  requestFrame(callback: (time: number) => void): void;
  /** Runs `callback` after the current task (the frame's work) is done. */
  afterTask(callback: () => void): void;
  delay(callback: () => void, ms: number): void;
  hidden(): boolean;
}

export interface IdleScheduler {
  request(callback: IdleRequestCallback, options?: IdleRequestOptions): number;
  cancel(id: number): void;
}

interface Waiting {
  callback: IdleRequestCallback;
  timeoutAt: number;
}

export function createIdleScheduler(env: IdleEnvironment): IdleScheduler {
  const waiting = new Map<number, Waiting>();
  let nextId = 1;
  let scheduled = false;

  const runSlice = (deadlineAt: number) => {
    scheduled = false;
    const remaining = () => Math.max(0, deadlineAt - env.now());
    for (const [id, entry] of [...waiting]) {
      if (!waiting.has(id)) continue;
      const late = env.now() >= entry.timeoutAt;
      if (remaining() <= 0 && !late) continue;
      waiting.delete(id);
      try {
        entry.callback({ didTimeout: late, timeRemaining: remaining });
      } catch (error) {
        // A throwing callback must not stop the others; report it as the browser would.
        env.delay(() => {
          throw error;
        }, 0);
      }
    }
    schedule();
  };

  const schedule = () => {
    if (scheduled || waiting.size === 0) return;
    scheduled = true;
    if (env.hidden()) {
      env.delay(() => runSlice(env.now() + HIDDEN_SLICE_MS), HIDDEN_DELAY_MS);
      return;
    }
    env.requestFrame((frameStart) => {
      env.afterTask(() => {
        const frameEnd = frameStart + FRAME_MS - FRAME_MARGIN_MS;
        runSlice(Math.min(frameEnd, env.now() + MAX_SLICE_MS));
      });
    });
  };

  return {
    request(callback, options) {
      const id = nextId++;
      const timeout = options?.timeout ?? 0;
      waiting.set(id, { callback, timeoutAt: timeout > 0 ? env.now() + timeout : Number.POSITIVE_INFINITY });
      schedule();
      return id;
    },
    cancel(id) {
      waiting.delete(id);
    },
  };
}

/** Installs the scheduler as `requestIdleCallback` where the browser has none. */
export function installIdleCallback(): void {
  if (typeof window.requestIdleCallback === "function") return;
  const channel = new MessageChannel();
  const tasks: Array<() => void> = [];
  channel.port1.onmessage = () => tasks.shift()?.();
  const scheduler = createIdleScheduler({
    now: () => performance.now(),
    requestFrame: (callback) => window.requestAnimationFrame(callback),
    afterTask: (callback) => {
      tasks.push(callback);
      channel.port2.postMessage(null);
    },
    delay: (callback, ms) => window.setTimeout(callback, ms),
    hidden: () => document.hidden,
  });
  window.requestIdleCallback = scheduler.request;
  window.cancelIdleCallback = scheduler.cancel;
}
