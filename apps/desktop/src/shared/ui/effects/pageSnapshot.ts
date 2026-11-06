// Commit-time copies stay inert, blank passwords and stub media; rasters never clone.
import { isRendered } from "../../browser/isRendered";
const rasterVisibility = { opacityProperty: true, visibilityProperty: true };
const MEDIA = "iframe,video,audio,object,embed";
type Edges = Pick<DOMRect, "left" | "top" | "right" | "bottom">;
const beyond = (box: Edges, clip: Edges) => box.bottom < clip.top || box.top > clip.bottom ||
  box.right < clip.left || box.left > clip.right;
/**
 * Prune hidden tabs and branches out of sight (off the root, or scrolled out of a scroller's
 * box), keeping one flow box per omitted branch.
 */
function* painted(root: HTMLElement) {
  const bounds = root.getBoundingClientRect(), cut = new WeakSet<Node>();
  const boxes = new WeakMap<Node, DOMRect>(), hidden = new WeakSet<Node>(); boxes.set(root, bounds);
  // What each element's children can show through: the root, narrowed by every clipping scroller.
  const clips = new WeakMap<Node, Edges>(); clips.set(root, bounds);
  const clipOf = (node: Element, box: DOMRect, outer: Edges): Edges => {
    if (node.scrollHeight <= node.clientHeight && node.scrollWidth <= node.clientWidth) return outer;
    if (getComputedStyle(node).overflow.split(" ").every(value => value === "visible")) return outer;
    return { left: Math.max(outer.left, box.left), top: Math.max(outer.top, box.top),
      right: Math.min(outer.right, box.right), bottom: Math.min(outer.bottom, box.bottom) };
  };
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, {
    acceptNode(node) {
      if (cut.has(node.parentNode!)) return NodeFilter.FILTER_REJECT;
      if (!(node instanceof Element) || node instanceof SVGElement) return NodeFilter.FILTER_ACCEPT;
      const box = node.getBoundingClientRect(); boxes.set(node, box);
      const empty = !box.width || !box.height;
      if (empty && getComputedStyle(node).display === "none") return NodeFilter.FILTER_REJECT;
      if (!empty && !isRendered(node)) return NodeFilter.FILTER_REJECT;
      const outer = clips.get(node.parentNode!) ?? bounds;
      clips.set(node, outer);
      if (node.matches(MEDIA)) cut.add(node);
      else if (empty) return NodeFilter.FILTER_ACCEPT;
      // A positioned box may escape its scroller's clip: only the root's bounds cut it then.
      else if (beyond(box, outer) && (beyond(box, bounds) ||
          !/absolute|fixed/.test(getComputedStyle(node).position))) cut.add(node);
      else clips.set(node, clipOf(node, box, outer));
      if (hidden.has(node.parentNode!) || !isRendered(node, rasterVisibility)) hidden.add(node);
      return NodeFilter.FILTER_ACCEPT;
    },
  });
  let node: Node | null = root;
  do { yield { node, box: boxes.get(node), stub: cut.has(node), hidden: hidden.has(node) }; }
  while ((node = walker.nextNode()) !== null);
}

export function pageSnapshot(root: HTMLElement) {
  const zoom = Number(getComputedStyle(document.documentElement).zoom) || 1;
  const copies = new Map<Node, Node>();
  for (const { node, box, stub } of painted(root)) {
    const media = stub && (node as Element).matches(MEDIA);
    const copy = media ? document.createElement("div") : node.cloneNode(false);
    if (node instanceof Element && copy instanceof HTMLElement) {
      if (stub) {
        copy.className = node.getAttribute("class") ?? "";
        copy.style.cssText = node.getAttribute("style") ?? "";
        if (getComputedStyle(node).display === "inline") copy.style.display = "inline-block";
        if (media) copy.classList.add("hub-snapshot-media");
        Object.assign(copy.style, { width: `${box!.width / zoom}px`,
          height: `${box!.height / zoom}px`, boxSizing: "border-box", flexShrink: "0" });
      }
      if (node instanceof HTMLInputElement)
        (copy as HTMLInputElement).value = node.type === "password" ? "" : node.value;
      if (node instanceof HTMLTextAreaElement) (copy as HTMLTextAreaElement).value = node.value;
      const overflow = node.scrollHeight > node.clientHeight || node.scrollWidth > node.clientWidth;
      if (node.scrollTop || node.scrollLeft ||
        (overflow && /auto|scroll/.test(getComputedStyle(node).overflow)))
        copy.dataset.snapshotScroll = `${node.scrollLeft},${node.scrollTop}`;
    }
    copies.set(node, copy); copies.get(node.parentNode!)?.appendChild(copy);
  }
  const clone = copies.get(root) as HTMLElement, box = root.getBoundingClientRect();
  clone.inert = true; clone.ariaHidden = "true";
  Object.assign(clone.style, { position: "absolute", inset: "0", margin: "0",
    width: `${box.width / zoom}px`, height: `${box.height / zoom}px` });
  return clone;
}

/** Rasterize only; reveal and arrival never copy live nodes or media. */
export function pageRaster(root: HTMLElement) {
  const box = root.getBoundingClientRect();
  const zoom = Number(getComputedStyle(document.documentElement).zoom) || 1;
  const raster = document.createElement("canvas"); raster.width = raster.height = 128;
  const paint = raster.getContext("2d")!;
  paint.scale(128 / box.width, 128 / box.height);
  paint.fillStyle = getComputedStyle(root).getPropertyValue("--hub-bg-window");
  paint.fillRect(0, 0, box.width, box.height);
  for (const { node, box: rect, stub, hidden } of painted(root)) {
    if (!(node instanceof HTMLElement) || !rect || stub || hidden) continue;
    const style = getComputedStyle(node), x = rect.x - box.x, y = rect.y - box.y;
    paint.fillStyle = style.backgroundColor; paint.fillRect(x, y, rect.width, rect.height);
    if (node instanceof HTMLImageElement && node.complete && node.naturalWidth)
      paint.drawImage(node, x, y, rect.width, rect.height);
    paint.fillStyle = style.color;
    paint.font = `${style.fontWeight} ${parseFloat(style.fontSize) * zoom}px ${style.fontFamily}`;
    for (const text of node.childNodes) {
      if (text.nodeType !== Node.TEXT_NODE || !text.textContent?.trim()) continue;
      const range = document.createRange(); range.selectNodeContents(text);
      const at = range.getBoundingClientRect();
      paint.fillText(text.textContent.trim(), at.x - box.x,
        at.y - box.y + parseFloat(style.fontSize) * zoom);
    }
  }
  return { raster, box: new DOMRect(box.x / zoom, box.y / zoom,
    box.width / zoom, box.height / zoom) };
}
export function restoreSnapshot(clone: HTMLElement) {
  for (const node of [clone, ...clone.querySelectorAll<HTMLElement>("[data-snapshot-scroll]")]) {
    if (!node.dataset.snapshotScroll) continue;
    const [left, top] = node.dataset.snapshotScroll.split(",").map(Number);
    node.scrollLeft = left; node.scrollTop = top;
  }
}
