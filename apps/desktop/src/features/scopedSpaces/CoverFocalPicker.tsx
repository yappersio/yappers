import { useId, useRef, type KeyboardEvent, type PointerEvent } from "react";

import { clampPercent, type CoverFocal } from "./coverEncoding";

/** One arrow key moves the focal point by this much; with Shift, by `FINE_STEP`. */
export const FOCAL_STEP = 5;
export const FINE_STEP = 1;

/** The point after `key` moved `focal`, or `null` when `key` moves nothing. */
export function focalAfterKey(focal: CoverFocal, key: string, fine: boolean): CoverFocal | null {
  const step = fine ? FINE_STEP : FOCAL_STEP;
  switch (key) {
    case "ArrowLeft": return { x: clampPercent(focal.x - step), y: focal.y };
    case "ArrowRight": return { x: clampPercent(focal.x + step), y: focal.y };
    case "ArrowUp": return { x: focal.x, y: clampPercent(focal.y - step) };
    case "ArrowDown": return { x: focal.x, y: clampPercent(focal.y + step) };
    default: return null;
  }
}

/** The focal point of a click or drag at (`x`, `y`) over a frame at `box`; `null` for a frame with no area. */
export function focalFromPoint(
  box: { left: number; top: number; width: number; height: number },
  x: number,
  y: number,
): CoverFocal | null {
  if (box.width <= 0 || box.height <= 0) return null;
  return {
    x: clampPercent(((x - box.left) / box.width) * 100),
    y: clampPercent(((y - box.top) / box.height) * 100),
  };
}

/**
 * The picture with the focal point on it (positions are physical: they are coordinates of the picture, as `object-position` is): the part a header of another shape keeps in view.
 * Click or drag to place it; the frame is one focusable control and the arrow keys move it by 5
 * percent, with Shift by 1. `band` (fractions of the picture) outlines the part a new upload is
 * cropped to, which moves with the point.
 */
export function CoverFocalPicker({ imageUrl, aspectRatio, focal, band, label, valueText, help, disabled = false, onChange }: {
  imageUrl: string;
  /** Width over height of the picture, so the frame fits it and a click maps to the picture. */
  aspectRatio: number;
  focal: CoverFocal;
  band?: { x: number; y: number; width: number; height: number };
  label: string;
  valueText: string;
  help: string;
  disabled?: boolean;
  onChange(focal: CoverFocal): void;
}) {
  const frame = useRef<HTMLDivElement>(null);
  const dragging = useRef(false);
  const helpId = useId();

  function place(event: PointerEvent<HTMLDivElement>) {
    const box = frame.current?.getBoundingClientRect();
    const next = box === undefined ? null : focalFromPoint(box, event.clientX, event.clientY);
    if (next !== null) onChange(next);
  }

  function onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const next = focalAfterKey(focal, event.key, event.shiftKey);
    if (next === null) return;
    event.preventDefault();
    onChange(next);
  }

  return (
    <div data-scope="cover-picker" data-part="root" className="hub-has-scope hub-scope-cover-picker hub-has-part hub-part-root">
      <div ref={frame} role="slider" tabIndex={disabled ? -1 : 0} aria-label={label} aria-valuemin={0} aria-valuemax={100}
        aria-valuenow={focal.x} aria-valuetext={valueText} aria-disabled={disabled || undefined}
        aria-describedby={helpId}
        data-scope="cover-picker" data-part="frame" data-disabled={disabled ? "" : undefined}
        style={{ aspectRatio: String(aspectRatio), inlineSize: `min(100%, calc(var(--hub-cover-picker-height, 14rem) * ${aspectRatio}))` }}
        className="hub-has-scope hub-scope-cover-picker hub-has-part hub-part-frame"
        onKeyDown={disabled ? undefined : onKeyDown}
        onPointerDown={disabled ? undefined : (event) => { dragging.current = true; event.currentTarget.setPointerCapture?.(event.pointerId); place(event); }}
        onPointerMove={(event) => { if (dragging.current) place(event); }}
        onPointerUp={() => { dragging.current = false; }}
        onPointerCancel={() => { dragging.current = false; }}
      >
        <img src={imageUrl} alt="" draggable={false} data-scope="cover-picker" data-part="image"
          className="hub-has-scope hub-scope-cover-picker hub-has-part hub-part-image" />
        {band !== undefined && (
          <span aria-hidden="true" data-scope="cover-picker" data-part="band"
            style={{ left: `${band.x * 100}%`, top: `${band.y * 100}%`,
              width: `${band.width * 100}%`, height: `${band.height * 100}%` }}
            className="hub-has-scope hub-scope-cover-picker hub-has-part hub-part-band" />
        )}
        <span aria-hidden="true" data-scope="cover-picker" data-part="marker"
          style={{ left: `${focal.x}%`, top: `${focal.y}%` }}
          className="hub-has-scope hub-scope-cover-picker hub-has-part hub-part-marker" />
      </div>
      <p id={helpId} data-scope="cover-picker" data-part="help" data-type="caption"
        className="hub-has-scope hub-scope-cover-picker hub-has-part hub-part-help">
        {help}
      </p>
    </div>
  );
}
