// Platform features and their fallbacks (design-system 5.6), detected once at
// startup; every package reads `FEATURES` and uses the fallback when a feature
// is missing, never deciding by inspecting DevTools. The OffscreenCanvas
// support of the effects worker is tested inside the worker itself (P1D).

export interface FeatureSupport {
  /** `document.startViewTransition`: the experience switch; else a scrim fade. */
  viewTransitions: boolean;
  /** `linear()` easing: springs S1 to S12; else sampled keyframes or the standard ease. */
  linearEasing: boolean;
  /** `interpolate-size`: Disclosure heights; else an instant open with a fade. */
  interpolateSize: boolean;
  /** `field-sizing: content`: TextArea auto-grow; else a measured mirror. */
  fieldSizing: boolean;
  /** Scroll-driven animations: Tier B thumbs and edge fades; else one rAF writer. */
  scrollDrivenAnimations: boolean;
  /** CSS `round()`: the Pixel City frame unit; else a fixed 2 px. */
  cssRound: boolean;
  /** `long-animation-frame` entries for the frame logger; else `longtask`. */
  longAnimationFrame: boolean;
}

export interface FeatureProbe {
  document: { startViewTransition?: unknown } | null;
  supports: (property: string, value?: string) => boolean;
  entryTypes: readonly string[];
}

export function detectFeatures(probe: FeatureProbe): FeatureSupport {
  const supports = (property: string, value?: string) => {
    try {
      return value === undefined ? probe.supports(property) : probe.supports(property, value);
    } catch {
      return false;
    }
  };
  return {
    viewTransitions:
      probe.document !== null && typeof probe.document.startViewTransition === "function",
    linearEasing: supports("transition-timing-function", "linear(0, 1)"),
    interpolateSize: supports("interpolate-size", "allow-keywords"),
    fieldSizing: supports("field-sizing", "content"),
    scrollDrivenAnimations: supports("animation-timeline: scroll()"),
    cssRound: supports("width", "round(nearest, 2.5px, 1px)"),
    longAnimationFrame: probe.entryTypes.includes("long-animation-frame"),
  };
}

function browserProbe(): FeatureProbe {
  if (typeof window === "undefined" || typeof CSS === "undefined") {
    return { document: null, supports: () => false, entryTypes: [] };
  }
  return {
    document: window.document,
    supports: (property, value) =>
      value === undefined ? CSS.supports(property) : CSS.supports(property, value),
    entryTypes:
      typeof PerformanceObserver === "undefined" ? [] : PerformanceObserver.supportedEntryTypes,
  };
}

export const FEATURES: FeatureSupport = detectFeatures(browserProbe());

/** Development builds log the table once, when this module loads (design-system 5.6). */
if (import.meta.env.DEV && typeof window !== "undefined") console.info("[hub] platform features", FEATURES);

// ---------------------------------------------------------------------------
// The graphics safety check (design-system 2.11): on a device's first run,
// a software renderer or a p95 frame interval above 20 ms over the first 120
// idle frames tunes material and ambient down. Idle means after the first
// render has settled: an idle callback (with a timeout), then a quiet delay.
// Intervals spanning a hidden window are discarded: a hidden document gets no
// animation frames, so every visibility change starts a new baseline.

/** Frames sampled by the check. */
export const SAFETY_FRAMES = 120;
/** A p95 frame interval above this means the device cannot keep up. */
export const SAFETY_P95_MS = 20;
/** The idle callback that starts the check fires within this long. */
export const SAFETY_IDLE_TIMEOUT_MS = 2_000;
/** Then the check waits this long before its first frame. */
export const SAFETY_QUIET_MS = 1_000;

const SOFTWARE_RENDERERS = /SwiftShader|Microsoft Basic Render Driver/i;

export function isSoftwareRenderer(renderer: string): boolean {
  return SOFTWARE_RENDERERS.test(renderer);
}

/** The clocks and signals the check runs on (the browser's, or fakes in tests). */
export interface SafetyCheckHost {
  requestIdle(callback: () => void, timeoutMs: number): () => void;
  setTimer(callback: () => void, ms: number): () => void;
  requestFrame(callback: (time: number) => void): () => void;
  hidden(): boolean;
  /** Calls `listener` on every visibility change; returns its remover. */
  onVisibilityChange(listener: () => void): () => void;
  /** The WebGL renderer string, or null when unknown. */
  renderer(): string | null;
}

/**
 * Starts the check (call it once the first render has settled); resolves the
 * callback with true when the device needs tuning. Returns a cancel function.
 */
export function startGraphicsCheck(host: SafetyCheckHost, onResult: (needsTuning: boolean) => void): () => void {
  let cancelCurrent: () => void = () => undefined;
  let cancelled = false;
  const renderer = host.renderer();
  if (renderer !== null && isSoftwareRenderer(renderer)) {
    onResult(true);
    return () => undefined;
  }
  const intervals: number[] = [];
  let last: number | null = null;
  const stopWatching = host.onVisibilityChange(() => {
    last = null;
  });
  const frame = (time: number) => {
    if (cancelled) return;
    if (host.hidden()) {
      last = null;
    } else {
      if (last !== null) intervals.push(time - last);
      last = time;
    }
    if (intervals.length < SAFETY_FRAMES) {
      cancelCurrent = host.requestFrame(frame);
      return;
    }
    stopWatching();
    const sorted = [...intervals].sort((a, b) => a - b);
    onResult(sorted[Math.floor(sorted.length * 0.95)] > SAFETY_P95_MS);
  };
  cancelCurrent = host.requestIdle(() => {
    cancelCurrent = host.setTimer(() => {
      cancelCurrent = host.requestFrame(frame);
    }, SAFETY_QUIET_MS);
  }, SAFETY_IDLE_TIMEOUT_MS);
  return () => {
    cancelled = true;
    cancelCurrent();
    stopWatching();
  };
}

function webglRenderer(): string | null {
  try {
    const gl = document.createElement("canvas").getContext("webgl");
    if (gl === null) return null;
    const info = gl.getExtension("WEBGL_debug_renderer_info");
    const renderer: unknown =
      info === null ? gl.getParameter(gl.RENDERER) : gl.getParameter(info.UNMASKED_RENDERER_WEBGL);
    gl.getExtension("WEBGL_lose_context")?.loseContext();
    return typeof renderer === "string" ? renderer : null;
  } catch {
    return null;
  }
}

/** The browser host of the check. */
export function browserSafetyHost(win: Window): SafetyCheckHost {
  return {
    requestIdle(callback, timeoutMs) {
      const id = win.requestIdleCallback(callback, { timeout: timeoutMs });
      return () => win.cancelIdleCallback(id);
    },
    setTimer(callback, ms) {
      const id = win.setTimeout(callback, ms);
      return () => win.clearTimeout(id);
    },
    requestFrame(callback) {
      const id = win.requestAnimationFrame(callback);
      return () => win.cancelAnimationFrame(id);
    },
    hidden: () => win.document.visibilityState === "hidden",
    onVisibilityChange(listener) {
      win.document.addEventListener("visibilitychange", listener);
      return () => win.document.removeEventListener("visibilitychange", listener);
    },
    renderer: webglRenderer,
  };
}
