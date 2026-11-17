import { useEffect, useRef, useState, type CSSProperties } from "react";

import type { ActivityItemSnapshot } from "../../bridge/backend";
import { useDecor } from "../../shared/theme/decorSlots";
import { getThemePack } from "../../shared/theme/packRegistry";
import { useAppearance } from "../../shared/theme/useAppearance";
import { useDocumentMotionPause } from "../../shared/ui/motion/useDocumentMotionPause";

const MAX_PULSES_PER_RENDER = 4;
/** Keep at most this many live pulses (the busiest pack's slot count). */
const MAX_LIVE_PULSES = 8;
/** A look without a slot count draws three arcs or rails. */
const DEFAULT_SLOTS = 3;

interface Pulse {
  id: string;
  /** Which static arc, tick or log slot this arrival plays on. */
  slot: number;
}

/**
 * The Activity header's traffic motif (design-system 4.x.1, 10.16): 240 x 48,
 * one look per experience, compositor-only (`offset-distance` or
 * `transform`, never `stroke-dashoffset` or `getImageData`). Static except
 * for one one-shot play per arriving item; paused entirely offscreen or
 * under the document motion pause, and frozen at its rest frame under
 * `:root[data-hub-motion="reduced"]` (the skin's job, not this component's).
 */
export function ActivityTraffic({ items }: { items: readonly ActivityItemSnapshot[] }) {
  const { effective } = useAppearance();
  const TrafficArt = useDecor("TrafficArt");
  const documentPaused = useDocumentMotionPause();
  const rootRef = useRef<HTMLDivElement>(null);
  const [offscreen, setOffscreen] = useState(false);
  const seen = useRef<Set<string> | null>(null);
  const nextSlot = useRef(0);
  const [pulses, setPulses] = useState<Pulse[]>([]);

  useEffect(() => {
    const root = rootRef.current;
    if (root === null || typeof IntersectionObserver === "undefined") return;
    const observer = new IntersectionObserver(([entry]) => setOffscreen(!entry?.isIntersecting));
    observer.observe(root);
    return () => observer.disconnect();
  }, []);

  const slotCount = getThemePack(effective.experience).activityTrafficSlots ?? DEFAULT_SLOTS;
  const ids = items.map((item) => `${item.deliveryId}:${item.deliveryRevision}`);
  if (seen.current === null && items.length === 0) {
    // Still loading (no items to seed yet): wait for the first real page
    // before tracking arrivals, so it never reads as a burst of them.
  } else if (seen.current === null) {
    // The first page of history is already there, not "arriving".
    seen.current = new Set(ids);
  } else {
    const arrivals: Pulse[] = [];
    for (const id of ids) {
      if (seen.current.has(id) || arrivals.length >= MAX_PULSES_PER_RENDER) continue;
      arrivals.push({ id, slot: nextSlot.current % slotCount });
      nextSlot.current += 1;
    }
    if (arrivals.length > 0) {
      seen.current = new Set(ids);
      setPulses((current) => [...current, ...arrivals].slice(-MAX_LIVE_PULSES));
    }
  }

  const paused = documentPaused || offscreen;

  return (
    <div
      ref={rootRef}
      className="activity-traffic hub-has-scope hub-scope-activity-traffic hub-has-part hub-part-root"
      data-scope="activity-traffic"
      data-part="root"
      data-look={effective.experience}
      data-motion-paused={paused ? "hidden" : "visible"}
      aria-hidden="true"
    >
      <TrafficArt />
      {!paused &&
        pulses.map((pulse) => (
          <span
            key={pulse.id}
            data-scope="activity-traffic"
            data-part="pulse"
            data-slot={pulse.slot}
            style={{ "--traffic-slot": pulse.slot } as CSSProperties}
            onAnimationEnd={() => setPulses((current) => current.filter((entry) => entry.id !== pulse.id))}
            className="hub-has-scope hub-scope-activity-traffic hub-has-part hub-part-pulse"
          />
        ))}
    </div>
  );
}
