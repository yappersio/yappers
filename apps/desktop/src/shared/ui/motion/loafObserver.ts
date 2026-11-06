// Long animation frames (design-system 5.5, 5.6) for the development frame
// logger and the hidden "/perf-diags" report: `long-animation-frame` entries
// where the engine has them, else `longtask` entries. Observed only while a
// transition is logged or a step is measured.

import { FEATURES } from "../../theme/featureSupport";

export interface LongFrame {
  startTime: number;
  duration: number;
  /** Time the frame blocked input; `longtask` entries report their whole duration. */
  blockingDuration: number;
  source: "long-animation-frame" | "longtask";
}

interface LoafEntry extends PerformanceEntry {
  blockingDuration?: number;
}

/** The entry type long frames are observed with here; `null` where the engine has neither (WebKit). */
export function longFrameSource(): LongFrame["source"] | null {
  if (typeof PerformanceObserver === "undefined") return null;
  const source = FEATURES.longAnimationFrame ? "long-animation-frame" : "longtask";
  return PerformanceObserver.supportedEntryTypes.includes(source) ? source : null;
}

/** Calls `onFrame` for every long frame until the returned function runs; a no-op without support. */
export function observeLongFrames(onFrame: (frame: LongFrame) => void): () => void {
  const source = longFrameSource();
  if (source === null) return () => undefined;
  const observer = new PerformanceObserver((list) => {
    for (const entry of list.getEntries() as LoafEntry[]) {
      onFrame({
        startTime: entry.startTime,
        duration: entry.duration,
        blockingDuration: entry.blockingDuration ?? entry.duration,
        source,
      });
    }
  });
  observer.observe({ type: source, buffered: false });
  return () => observer.disconnect();
}
