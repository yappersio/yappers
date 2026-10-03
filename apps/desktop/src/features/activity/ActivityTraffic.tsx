import { useEffect, useRef, useState, type CSSProperties } from "react";

import type { ActivityItemSnapshot } from "../../bridge/backend";
import { useAppearance } from "../../shared/theme/useAppearance";
import type { ExperienceId } from "../../shared/theme/experiences";
import { useDocumentMotionPause } from "../../shared/ui/motion/useDocumentMotionPause";

const MAX_PULSES_PER_RENDER = 4;
/** Sky, Night and Horizon draw this many static arcs/rails; each arrival takes the next one in turn. */
const ARC_COUNT = 3;
/** Aperture's engraved scale and Relay's log line keep this many marks. */
const MARK_COUNT = 8;
/** Pixel City's stepped wire between its two computers (the skin's pulse follows the same path). */
const PIXEL_WIRE = "M 24 20 H 80 V 28 H 160 V 20 H 216";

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

  const slotCount = effective.experience === "lens" || effective.experience === "relay" ? MARK_COUNT : ARC_COUNT;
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
      setPulses((current) => [...current, ...arrivals].slice(-MARK_COUNT));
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
      <TrafficArt look={effective.experience} />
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

/** The look's static geometry (arcs, rail, scale, wire or log line); the moving parts are `[data-part="pulse"]`. */
function TrafficArt({ look }: { look: ExperienceId }) {
  if (look === "sky") {
    return (
      <svg viewBox="0 0 240 48" role="presentation">
        <path data-part="arc" data-slot="0" d="M 0 40 Q 60 4 120 40"
          className="hub-has-part hub-part-arc"
        />
        <path data-part="arc" data-slot="1" d="M 40 44 Q 100 10 160 44"
          className="hub-has-part hub-part-arc"
        />
        <path data-part="arc" data-slot="2" d="M 100 40 Q 170 4 240 40"
          className="hub-has-part hub-part-arc"
        />
      </svg>
    );
  }
  if (look === "night") {
    return (
      <svg viewBox="0 0 240 48" role="presentation">
        <path data-part="rail" d="M 0 24 L 240 24"
          className="hub-has-part hub-part-rail"
        />
        {[0, 1, 2].map((slot) => (
          <circle key={slot} data-part="station" data-slot={slot} cx={40 + slot * 80} cy="24" r="4"
            className="hub-has-part hub-part-station"
          />
        ))}
      </svg>
    );
  }
  if (look === "lens") {
    return (
      <svg viewBox="0 0 240 48" role="presentation">
        <path data-part="scale" d="M 8 24 L 232 24"
          className="hub-has-part hub-part-scale"
        />
        {Array.from({ length: MARK_COUNT }, (_, tick) => (
          <path key={tick} data-part="tick" data-slot={tick} d={`M ${8 + tick * 28} 16 L ${8 + tick * 28} 32`}
            className="hub-has-part hub-part-tick"
          />
        ))}
      </svg>
    );
  }
  if (look === "horizon") {
    return (
      <svg viewBox="0 0 240 48" role="presentation">
        {[0, 1, 2].map((slot) => (
          <path key={slot} data-part="arc" data-slot={slot} d={`M ${slot * 80} 44 Q ${slot * 80 + 40} 8 ${slot * 80 + 80} 44`}
            className="hub-has-part hub-part-arc"
          />
        ))}
      </svg>
    );
  }
  if (look === "pixel") {
    // Two little computers (the link map's device sprite, at 2 px a cell) on a stepped wire
    // with a junction at each step; the packet steps along the same wire (PIXEL_WIRE).
    return (
      <svg viewBox="0 0 240 48" role="presentation" shapeRendering="crispEdges">
        <path data-part="wire" d={PIXEL_WIRE}
          className="hub-has-part hub-part-wire"
        />
        {[80, 160].map((x) => (
          <rect key={x} data-part="junction" x={x - 3} y="21" width="6" height="6"
            className="hub-has-part hub-part-junction"
          />
        ))}
        {[4, 216].map((x) => (
          <g key={x} data-part="device"
            className="hub-has-part hub-part-device"
          >
            <rect data-part="device-screen" x={x + 1} y="13" width="18" height="12"
              className="hub-has-part hub-part-device-screen"
            />
            <rect data-part="device-stand" x={x + 6} y="28" width="8" height="2"
              className="hub-has-part hub-part-device-stand"
            />
          </g>
        ))}
      </svg>
    );
  }
  return (
    <svg viewBox="0 0 240 48" role="presentation">
      <path data-part="log-rule" d="M 4 40 L 236 40"
        className="hub-has-part hub-part-log-rule"
      />
      {Array.from({ length: MARK_COUNT }, (_, slot) => (
        <rect key={slot} data-part="log-cell" data-slot={slot} x={4 + slot * 29} y="10" width="24" height="20"
          className="hub-has-part hub-part-log-cell"
        />
      ))}
    </svg>
  );
}
