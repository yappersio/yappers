// Labels are DOM over the orbit canvas. The data reads first: a label never covers another label,
// and the lower-priority one hides until its node is hovered or the label itself is focused.

export interface OrbitLabelPlacement {
  element: HTMLElement;
  /** Desired centre, in canvas pixels. */
  x: number;
  y: number;
  /** Lower draws first: this device, people, own devices, servers, relays, unknown. */
  priority: number;
}

interface Size {
  key: string;
  width: number;
  height: number;
}

let sizes = new WeakMap<HTMLElement, Size>();
let measuredWidth = 0;
let measuredFonts = "";

/** One line, never wider than the map's quiet label budget. */
export function truncateOrbitLabel(text: string, limit = 18): string {
  const chars = [...text.trim()];
  return chars.length > limit ? `${chars.slice(0, limit - 1).join("")}…` : chars.join("");
}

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
 * Places labels at their node, clamped inside the map, and hides any that would overlap an
 * already placed higher-priority label. Hiding is a data state so hover/focus can reveal it
 * without changing the settled layout.
 */
export function placeOrbitLabels(labels: readonly OrbitLabelPlacement[], width: number, height: number): void {
  // Width or web-font changes can reveal, hide or resize labels; their measured boxes follow.
  const fonts = typeof document === "undefined" ? "" : document.fonts?.status ?? "";
  if (width !== measuredWidth || fonts !== measuredFonts) {
    measuredWidth = width;
    measuredFonts = fonts;
    sizes = new WeakMap();
  }
  const placed: { left: number; right: number; top: number; bottom: number }[] = [];
  const edge = 8;
  const ordered = [...labels].sort((left, right) => left.priority - right.priority);
  for (const label of ordered) {
    if (label.element.hidden) continue;
    const { width: w, height: h } = measure(label.element);
    if (w === 0 || h === 0) continue;
    const centreX = Math.min(width - w / 2 - edge, Math.max(w / 2 + edge, label.x));
    const top = Math.max(edge, Math.min(height - h - edge, label.y + 10));
    const box = { left: centreX - w / 2, right: centreX + w / 2, top, bottom: top + h };
    const collides = placed.some((other) => box.left < other.right + 6 && box.right > other.left - 6 &&
      box.top < other.bottom + 6 && box.bottom > other.top - 6);
    label.element.dataset.collided = collides ? "true" : "false";
    label.element.style.transform =
      `translate(${Math.round(centreX)}px, ${Math.round(top - 10)}px) translate(-50%, 10px)`;
    if (!collides) placed.push(box);
  }
}
