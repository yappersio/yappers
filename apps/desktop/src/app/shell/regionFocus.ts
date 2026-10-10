// Region focus (design-system 8.3): F6 and Shift+F6 cycle the shell's
// regions in DOM order -- title strip, system navigation, switcher, nav
// column, stage, context column, toast region -- skipping the ones not on
// screen. Focus lands on the region's last focused element, else its first
// focusable one, else the region itself -- only elements in the sequential
// focus order count (a roving group's tab stop, never its other items or the
// caption buttons, which are outside the tab order). Regions are marked with
// `data-region`; the toast region is the toast viewport P1C renders.

export const REGION_ORDER = ["banner", "sysnav", "switcher", "nav", "stage", "context", "toasts"] as const;
export type RegionName = (typeof REGION_ORDER)[number];

/**
 * The region F6 moves to from `current` among `available` (pure). From
 * outside every region, F6 starts at the first one and Shift+F6 at the last.
 */
export function nextRegion(
  available: readonly RegionName[],
  current: RegionName | null,
  direction: 1 | -1,
): RegionName | null {
  const present = REGION_ORDER.filter((name) => available.includes(name));
  if (present.length === 0) return null;
  const index = current === null ? -1 : present.indexOf(current);
  if (index === -1) return direction === 1 ? present[0] : present[present.length - 1];
  return present[(index + direction + present.length) % present.length];
}

const REGION_ATTRIBUTE = "data-region";
const TOASTS_SELECTOR = '[data-scope="toast"][data-part="viewport"]';
const FOCUSABLE =
  'a[href], button:not([disabled]), input:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"]), [data-tabindex], [contenteditable="true"]';

function isRegionName(value: string | undefined): value is RegionName {
  return value !== undefined && (REGION_ORDER as readonly string[]).includes(value);
}

function regionElement(doc: Document, name: RegionName): HTMLElement | null {
  if (name === "toasts") {
    const viewport = doc.querySelector<HTMLElement>(TOASTS_SELECTOR);
    return viewport !== null && viewport.childElementCount > 0 ? viewport : null;
  }
  return doc.querySelector<HTMLElement>(`[${REGION_ATTRIBUTE}="${name}"]`);
}

function visible(element: Element): boolean {
  if (element.closest("[inert]") !== null) return false;
  // A layout may dissolve a region's box (`display: contents`) and place its
  // parts itself: the region is on screen when one of them is.
  if (getComputedStyle(element).display === "contents") return [...element.children].some(visible);
  const rect = element.getBoundingClientRect();
  return rect.width > 0 && rect.height > 0;
}

/** The innermost region holding `element`. */
export function focusRegionOf(element: Element | null): RegionName | null {
  if (element === null) return null;
  if (element.closest(TOASTS_SELECTOR) !== null) return "toasts";
  let holder = element.closest<HTMLElement>(`[${REGION_ATTRIBUTE}]`);
  while (holder !== null) {
    const name = holder.getAttribute(REGION_ATTRIBUTE) ?? undefined;
    if (isRegionName(name)) return name;
    // Portal animation hosts also use data-region (stageHeader/navHeader).
    holder = holder.parentElement?.closest<HTMLElement>(`[${REGION_ATTRIBUTE}]`) ?? null;
  }
  return null;
}

/** Whether `element` belongs to `region` itself, not to a region nested inside it. */
function ownedBy(element: Element, name: RegionName): boolean {
  return focusRegionOf(element) === name;
}

// Region history must not own a removed route's DOM subtree.
const lastFocused = new Map<RegionName, WeakRef<HTMLElement>>();

/** Whether Tab can reach `element` (its tab index is not negative). */
function inTabOrder(element: HTMLElement): boolean {
  // FloatingPortal temporarily removes physical tab stops while preserving their logical order.
  const preserved = element.getAttribute("data-tabindex");
  if (preserved !== null) return preserved === "" || Number(preserved) >= 0;
  return element.tabIndex >= 0;
}

function focusInto(element: HTMLElement, name: RegionName): void {
  const remembered = lastFocused.get(name)?.deref();
  if (
    remembered !== undefined &&
    remembered.isConnected &&
    ownedBy(remembered, name) &&
    inTabOrder(remembered) &&
    visible(remembered)
  ) {
    remembered.focus({ preventScroll: true });
    return;
  }
  const portals = (element.getAttribute("aria-owns") ?? "").split(/\s+/u)
    .map((id) => element.ownerDocument.getElementById(id)).filter((portal) => portal !== null);
  const first = [
    ...portals.flatMap((portal) => [...portal.querySelectorAll<HTMLElement>(FOCUSABLE)]),
    ...element.querySelectorAll<HTMLElement>(FOCUSABLE),
  ].find(
    (candidate) => ownedBy(candidate, name) && inTabOrder(candidate) && visible(candidate),
  );
  if (first !== undefined) {
    first.focus({ preventScroll: true });
    return;
  }
  if (!element.hasAttribute("tabindex")) element.tabIndex = -1;
  element.focus({ preventScroll: true });
}

/** Moves focus one region forward or back; returns whether it moved. */
export function cycleRegion(doc: Document, direction: 1 | -1): boolean {
  const available = REGION_ORDER.filter((name) => {
    const element = regionElement(doc, name);
    return element !== null && visible(element);
  });
  const target = nextRegion(available, focusRegionOf(doc.activeElement), direction);
  if (target === null) return false;
  const element = regionElement(doc, target);
  if (element === null) return false;
  focusInto(element, target);
  return true;
}

/** Remembers the last focused element of each region; returns the removal. */
export function trackRegionFocus(doc: Document): () => void {
  const onFocusIn = (event: FocusEvent) => {
    if (!(event.target instanceof HTMLElement) || !inTabOrder(event.target)) return;
    const name = focusRegionOf(event.target);
    if (name !== null) lastFocused.set(name, new WeakRef(event.target));
  };
  doc.addEventListener("focusin", onFocusIn);
  return () => {
    doc.removeEventListener("focusin", onFocusIn);
    lastFocused.clear();
  };
}
