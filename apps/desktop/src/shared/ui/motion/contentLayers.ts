// A region's content apart from the surfaces it sits on (design-system 5.2): what a motion may fade,
// move or hold while every surface -- a look's card, its header bar, the composer's pill, glass --
// stays exactly as it is at rest. A fade on an ancestor of a glass surface would cut that glass off
// from the backdrop it blurs (an element under opacity below 1 is its descendants' backdrop root),
// and a fade on a surface shows what is behind it; content alone has neither problem.

/** Whether `style` paints a surface (a fill, an image, a shadow, an edge or glass) rather than only content. */
export function paintsSurface(style: CSSStyleDeclaration): boolean {
  return (
    style.backgroundColor !== "rgba(0, 0, 0, 0)" ||
    style.backgroundImage !== "none" ||
    style.boxShadow !== "none" ||
    style.borderTopStyle !== "none" ||
    style.borderBottomStyle !== "none" ||
    (style.backdropFilter !== undefined && style.backdropFilter !== "none")
  );
}

export interface ContentLayer {
  node: HTMLElement;
  box: { left: number; top: number; width: number; height: number };
}

const SURFACE_DEPTH = 6;
/** How many children of a container are looked at for surfaces of their own (a list of cards). */
const SURFACE_SCAN = 6;

/** Whether `element` holds surfaces of its own as wide as it (cards in a list), among its first children. */
function holdsSurfaces(element: HTMLElement, width: number): boolean {
  for (const child of Array.from(element.children).slice(0, SURFACE_SCAN)) {
    if (!(child instanceof HTMLElement)) continue;
    if (child.getBoundingClientRect().width < width * 0.9) continue;
    if (paintsSurface(getComputedStyle(child))) return true;
  }
  return false;
}

/**
 * The content layers of `region`: walking down from it, a child as wide as its parent that paints a
 * surface, that only wraps a few layers, or that lists surfaces of its own (cards), is walked into;
 * anything else is content, taken whole. An element with a transform of its own (a virtual row) is
 * left alone, so a motion never takes its place; so is anything not on screen.
 */
export function contentLayers(region: HTMLElement): ContentLayer[] {
  const layers: ContentLayer[] = [];
  const visit = (parent: HTMLElement, parentBox: ContentLayer["box"], depth: number) => {
    for (const child of Array.from(parent.children ?? [])) {
      if (!(child instanceof HTMLElement)) continue;
      const style = getComputedStyle(child);
      if (style.display === "contents") {
        visit(child, parentBox, depth);
        continue;
      }
      const rect = child.getBoundingClientRect();
      const box = { left: rect.left, top: rect.top, width: rect.width, height: rect.height };
      if (box.width === 0 || box.height === 0) continue;
      // Carry the stable panel host as a unit. Its header and body can both
      // be replaced while the outer sheet is still growing or shrinking.
      if (child.dataset.morphContent !== undefined) {
        layers.push({ node: child, box });
        continue;
      }
      const wide = box.width >= parentBox.width * 0.9;
      const wrapper = child.childElementCount > 0 && child.childElementCount <= 5;
      if (wide && depth < SURFACE_DEPTH && (paintsSurface(style) || wrapper || holdsSurfaces(child, box.width))) {
        visit(child, box, depth + 1);
      } else if (style.transform === "none") layers.push({ node: child, box });
    }
  };
  const rect = region.getBoundingClientRect();
  visit(region, { left: rect.left, top: rect.top, width: rect.width, height: rect.height }, 0);
  return layers;
}
