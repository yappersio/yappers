import { anatomyClass } from "../anatomy";
import { useEffect, useRef, useState, type CSSProperties } from "react";

export interface HubMeterProps {
  /** `0..1`, driven by a motion value at up to 30 Hz (design-system 6.33). */
  value: number;
  label: string;
  className?: string;
  /**
   * `0..1`: a line across the scale that marks a limit (the voice gate's
   * threshold). It is a line to see, not a second value to read: the
   * control that sets it names it.
   */
  threshold?: number;
  /**
   * With a `threshold`: whether the level counts as past it (the voice gate
   * lets it through). A level that does not is drawn quiet.
   */
  passing?: boolean;
}

const ARIA_MIN_INTERVAL_MS = 1000;
const ARIA_MIN_DELTA = 0.1;

function unit(value: number): number {
  return Math.min(1, Math.max(0, value));
}

/**
 * A live level meter (voice-activity threshold and similar): the visual
 * `range` tracks `value` instantly through the `--p` custom property, but
 * `aria-valuenow` updates at most once a second or on a 10-point move
 * (design-system 6.33), so assistive technology is not read a torrent of
 * numbers for a value that moves every frame.
 */
export function HubMeter({ value, label, className, threshold, passing }: HubMeterProps) {
  const clamped = unit(value);
  const [announced, setAnnounced] = useState(clamped);
  const lastAnnouncedAt = useRef(0);
  const lastAnnouncedValue = useRef(clamped);

  useEffect(() => {
    const now = Date.now();
    const movedEnough = Math.abs(clamped - lastAnnouncedValue.current) >= ARIA_MIN_DELTA;
    const dueForUpdate = now - lastAnnouncedAt.current >= ARIA_MIN_INTERVAL_MS;
    if (!movedEnough && !dueForUpdate) return;
    lastAnnouncedAt.current = now;
    lastAnnouncedValue.current = clamped;
    setAnnounced(clamped);
  }, [clamped]);

  return (
    <div
      className={anatomyClass("meter", "root", ["hub-meter", className].filter(Boolean).join(" "))}
      role="meter"
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(announced * 100)}
      aria-label={label}
      data-scope="meter"
      data-part="root"
      data-passing={threshold === undefined || passing === undefined ? undefined : String(passing)}
    >
      <span data-scope="meter" data-part="track" className="hub-has-scope hub-scope-meter hub-has-part hub-part-track">
        <span data-scope="meter" data-part="range" style={{ "--p": clamped } as CSSProperties} className="hub-has-scope hub-scope-meter hub-has-part hub-part-range" />
      </span>
      {threshold !== undefined && (
        <span
          data-scope="meter"
          data-part="threshold"
          aria-hidden="true"
          style={{ "--t": unit(threshold) } as CSSProperties} className="hub-has-scope hub-scope-meter hub-has-part hub-part-threshold"
        />
      )}
    </div>
  );
}
