import { anatomyClass } from "../anatomy";
import type { CSSProperties } from "react";

export interface HubProgressProps {
  /** `0..1`; omit for an indeterminate bar (design-system 6.33). */
  value?: number;
  /** The accessible name, when the progress bar has no visible label of its own. */
  label?: string;
  /** A precise readout, e.g. "4.2 MB of 12 MB"; falls back to a rounded percentage. */
  valueText?: string;
  className?: string;
}

/**
 * A linear progress bar: `range` scales with the spec's `--p` custom
 * property (never `width`, design-system 5.1/6.33), written once here, not
 * per animation frame -- only the (rAF-driven) determinate transfer cases
 * animate it continuously, and they own that loop themselves. Relay renders
 * it as a barcode fill and Pixel as segments, in the skin only.
 */
export function HubProgress({ value, label, valueText, className }: HubProgressProps) {
  const clamped = value === undefined ? undefined : Math.min(1, Math.max(0, value));
  return (
    <div
      className={anatomyClass("progress", "root", ["hub-progress", className].filter(Boolean).join(" "))}
      role="progressbar"
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={clamped === undefined ? undefined : Math.round(clamped * 100)}
      aria-valuetext={valueText ?? (clamped === undefined ? undefined : `${Math.round(clamped * 100)}%`)}
      aria-label={label}
      data-scope="progress"
      data-part="root"
      data-state={clamped === undefined ? "indeterminate" : "determinate"}
    >
      <span data-scope="progress" data-part="track" className="hub-has-scope hub-scope-progress hub-has-part hub-part-track">
        <span
          data-scope="progress"
          data-part="range"
          style={clamped === undefined ? undefined : ({ "--p": clamped } as CSSProperties)} className="hub-has-scope hub-scope-progress hub-has-part hub-part-range"
        />
      </span>
    </div>
  );
}
