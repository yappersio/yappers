import { useEffect, useRef, useState, type CSSProperties } from "react";

export interface HubMeterProps {
  /** `0..1`, driven by a motion value at up to 30 Hz (design-system 6.33). */
  value: number;
  label: string;
  className?: string;
}

const ARIA_MIN_INTERVAL_MS = 1000;
const ARIA_MIN_DELTA = 0.1;

/**
 * A live level meter (voice-activity threshold and similar): the visual
 * `range` tracks `value` instantly through the `--p` custom property, but
 * `aria-valuenow` updates at most once a second or on a 10-point move
 * (design-system 6.33), so assistive technology is not read a torrent of
 * numbers for a value that moves every frame.
 */
export function HubMeter({ value, label, className }: HubMeterProps) {
  const clamped = Math.min(1, Math.max(0, value));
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
      className={["hub-meter", className].filter(Boolean).join(" ")}
      role="meter"
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(announced * 100)}
      aria-label={label}
      data-scope="meter"
      data-part="root"
    >
      <span data-scope="meter" data-part="track">
        <span data-scope="meter" data-part="range" style={{ "--p": clamped } as CSSProperties} />
      </span>
    </div>
  );
}
