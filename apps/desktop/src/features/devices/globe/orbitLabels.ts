// Labels are DOM over the orbit canvas. Keeping them inside the map and clear of each other is
// what makes the HUD readable over a busy backdrop, including the Terminal glyph field.

export interface OrbitLabelPlacement {
  element: HTMLElement;
  /** Desired centre, in canvas pixels. */
  x: number;
  y: number;
}

interface Size {
  key: string;
  width: number;
  height: number;
}

let sizes = new WeakMap<HTMLElement, Size>();
let measuredWidth = 0;

/** Measuring every frame would force a layout after every transform write; text changes rarely. */
function measure(element: HTMLElement): Size {
  const key = element.textContent ?? "";
  const cached = sizes.get(element);
  if (cached !== undefined && cached.key === key) return cached;
  const next = { key, width: element.offsetWidth, height: element.offsetHeight };
  sizes.set(element, next);
  return next;
}

/**
 * Places labels in priority order, clamped to the canvas and nudged above or below earlier ones
 * when two nodes crowd together. Bounded work: a handful of labels and ten candidate offsets.
 */
export function placeOrbitLabels(labels: readonly OrbitLabelPlacement[], width: number, height: number): void {
  // A width change can reveal or hide labels through CSS; their measured boxes must follow.
  if (width !== measuredWidth) {
    measuredWidth = width;
    sizes = new WeakMap();
  }
  const placed: { left: number; right: number; top: number; bottom: number }[] = [];
  const edge = 8;
  for (const label of labels) {
    if (label.element.hidden) continue;
    const { width: w, height: h } = measure(label.element);
    if (w === 0 || h === 0) continue;
    const centreX = Math.min(width - w / 2 - edge, Math.max(w / 2 + edge, label.x));
    const desired = label.y + 10;
    let top = Math.max(edge, Math.min(height - h - edge, desired));
    for (let step = 0; step < 10; step += 1) {
      const offset = step === 0 ? 0 : (step % 2 === 1 ? -1 : 1) * Math.ceil(step / 2) * (h + 3);
      const candidate = Math.max(edge, Math.min(height - h - edge, desired + offset));
      const left = centreX - w / 2;
      const overlaps = placed.some((box) => left < box.right + 2 && left + w > box.left - 2 &&
        candidate < box.bottom + 2 && candidate + h > box.top - 2);
      top = candidate;
      if (!overlaps) break;
    }
    label.element.style.transform =
      `translate(${Math.round(centreX)}px, ${Math.round(top - 10)}px) translate(-50%, 10px)`;
    placed.push({ left: centreX - w / 2, right: centreX + w / 2, top, bottom: top + h });
  }
}
