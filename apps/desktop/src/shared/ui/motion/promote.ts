// Gesture promotion (design-system 5.1): the only script writer of
// `will-change` outside the portal engine. A drag or pinch target is promoted
// on `pointerdown` and released on `pointerup`, so its first frames are
// already on their own layer. Promotions nest per element; the promoted
// area outside portals stays under three viewports (development builds
// warn past it).

const promoted = new Map<HTMLElement, { count: number; area: number; previous: string }>();
let promotedArea = 0;

const VIEWPORT_BUDGET = 3;

/** Promotes `element` for a gesture; call the returned function on `pointerup` or cancel. */
export function promoteForGesture(element: HTMLElement): () => void {
  const entry = promoted.get(element);
  if (entry !== undefined) {
    entry.count += 1;
  } else {
    const box = element.getBoundingClientRect();
    const area = box.width * box.height;
    promoted.set(element, { count: 1, area, previous: element.style.willChange });
    promotedArea += area;
    element.style.willChange = "transform";
    if (import.meta.env.DEV && promotedArea > VIEWPORT_BUDGET * window.innerWidth * window.innerHeight) {
      console.warn("[hub] promoted area exceeds three viewports");
    }
  }
  let released = false;
  return () => {
    if (released) return;
    released = true;
    const current = promoted.get(element);
    if (current === undefined) return;
    current.count -= 1;
    if (current.count > 0) return;
    promoted.delete(element);
    promotedArea -= current.area;
    element.style.willChange = current.previous;
  };
}
