// WAAPI choreography (design-system 5.3.3 T11): every layer gets its own
// keyframes, all created in one task, paused, and started together with one
// explicit start time: by default the next frame's timeline time, so the
// clock starts at the first presented frame, never at the click. Keyframes
// animate `transform` and `opacity` only; per-segment easing goes on the
// keyframes. `hold` keeps each layer's last pose (`fill: forwards`).

/** One layer's animation. `pseudoElement` targets e.g. `::view-transition-new(root)`. */
export interface LayerAnimation {
  element: Element;
  keyframes: Keyframe[] | PropertyIndexedKeyframes;
  timing: KeyframeEffectOptions;
  pseudoElement?: string;
}

export interface ChoreographOptions {
  /** Start at the next frame's timeline time (default); false starts at the current time. */
  startAtNextFrame?: boolean;
  /** Hold every layer's final pose after it ends (`fill: forwards`). */
  hold?: boolean;
}

export interface Choreography {
  readonly animations: readonly Animation[];
  /**
   * Resolves with the shared start time (document timeline ms) once it is
   * assigned; `finish()` and `cancel()` before the first frame resolve it too.
   */
  readonly ready: Promise<number>;
  /** Resolves when every animation has finished; rejects if they are cancelled. */
  readonly finished: Promise<void>;
  /** The latest end time of any layer, in ms from the shared start. */
  readonly duration: number;
  /** Pauses every layer at `p` (0 to 1) of `duration`. */
  seek(p: number): void;
  /** Jumps every layer to its end (window hidden, interruptions). */
  finish(): void;
  cancel(): void;
}

const COMPOSITOR_PROPERTIES = new Set(["transform", "opacity", "offset", "easing", "composite"]);

/** Development builds warn about keyframes that would leave the compositor. */
function checkProperties(layer: LayerAnimation): void {
  const frames = Array.isArray(layer.keyframes) ? layer.keyframes : [layer.keyframes];
  for (const frame of frames) {
    for (const property of Object.keys(frame)) {
      if (!COMPOSITOR_PROPERTIES.has(property)) {
        console.warn(`[hub] choreograph animates "${property}"; only transform and opacity are allowed`);
      }
    }
  }
}

function holdFill(fill: FillMode | undefined): FillMode {
  if (fill === "backwards" || fill === "both") return "both";
  return "forwards";
}

function endTime(timing: KeyframeEffectOptions): number {
  const duration = typeof timing.duration === "number" ? timing.duration : 0;
  const iterations = timing.iterations ?? 1;
  const active = Number.isFinite(iterations) ? duration * iterations : duration;
  return Math.max(0, (timing.delay ?? 0) + active + (timing.endDelay ?? 0));
}

function isHidden(): boolean {
  return typeof document !== "undefined" && document.visibilityState === "hidden";
}

function timelineNow(): number {
  const time = document.timeline.currentTime;
  return typeof time === "number" ? time : performance.now();
}

/** Creates every layer's animation paused, then starts them all with one start time. */
export function choreograph(layers: readonly LayerAnimation[], options: ChoreographOptions = {}): Choreography {
  const hold = options.hold === true;
  const animations = layers.map((layer) => {
    if (import.meta.env.DEV) checkProperties(layer);
    const timing: KeyframeEffectOptions = {
      ...layer.timing,
      fill: hold ? holdFill(layer.timing.fill) : layer.timing.fill,
      pseudoElement: layer.pseudoElement,
    };
    const animation = layer.element.animate(layer.keyframes, timing);
    animation.pause();
    return animation;
  });
  const duration = layers.reduce((max, layer) => Math.max(max, endTime(layer.timing)), 0);
  let started = false;
  let frame = 0;
  let settleReady: (time: number) => void = () => undefined;
  const ready = new Promise<number>((resolve) => {
    settleReady = resolve;
  });
  /** Assigns the one start time once; later calls do nothing. */
  const start = (time: number) => {
    if (started) return;
    started = true;
    for (const animation of animations) animation.startTime = time;
    settleReady(time);
  };
  // A hidden document gets no frames: start at once so the scene can finish.
  if (options.startAtNextFrame === false || isHidden()) start(timelineNow());
  else frame = requestAnimationFrame(() => start(timelineNow()));
  const finished = Promise.all(animations.map((animation) => animation.finished)).then(() => undefined);
  finished.catch(() => undefined);

  return {
    animations,
    ready,
    finished,
    duration,
    seek(p) {
      const time = Math.max(0, Math.min(1, p)) * duration;
      for (const animation of animations) {
        animation.pause();
        animation.currentTime = time;
      }
    },
    finish() {
      cancelAnimationFrame(frame);
      start(timelineNow());
      for (const animation of animations) {
        try {
          animation.finish();
        } catch {
          // An infinite animation cannot finish; it keeps its pose.
        }
      }
    },
    cancel() {
      cancelAnimationFrame(frame);
      if (!started) {
        // Nothing ever played; `ready` still settles so no caller waits forever.
        started = true;
        settleReady(timelineNow());
      }
      for (const animation of animations) animation.cancel();
    },
  };
}

/**
 * Starts already-created paused animations together at the next frame (at
 * once while the document is hidden); resolves with that time.
 */
export function startTogether(animations: readonly Animation[]): Promise<number> {
  return new Promise((resolve) => {
    const start = () => {
      const time = timelineNow();
      for (const animation of animations) animation.startTime = time;
      resolve(time);
    };
    if (isHidden()) start();
    else requestAnimationFrame(start);
  });
}
