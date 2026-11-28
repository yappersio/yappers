// The Devices map's no-text-over-text rule. Runs in the page (serialized by capture.mjs):
// every visible text run's client rects in the map stage are compared, and a pair that shares
// more than half a pixel in both axes fails the screenshot case.

export function collectTextOverlaps() {
  const stage = document.querySelector(".devices-network-stage");
  if (stage === null) return [];
  const runs = [];
  let runId = 0;
  const walker = document.createTreeWalker(stage, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node !== null; node = walker.nextNode()) {
    const text = node.textContent?.replace(/\s+/gu, " ").trim() ?? "";
    if (text === "") continue;
    const element = node.parentElement;
    if (element === null || element.closest(".orbit-tip") !== null) continue;
    if (typeof element.checkVisibility === "function" &&
      !element.checkVisibility({ opacityProperty: true, visibilityProperty: true })) continue;
    const range = document.createRange();
    range.selectNodeContents(node);
    const id = runId++;
    for (const raw of range.getClientRects()) {
      if (raw.width < 0.5 || raw.height < 0.5) continue;
      let left = raw.left, right = raw.right, top = raw.top, bottom = raw.bottom;
      // Range rects describe the unclipped text; a truncating row (ellipsis) is only visible
      // inside its own clip box. Clip to every clipping ancestor before comparing.
      for (let box = element; box !== null && box !== stage; box = box.parentElement) {
        const css = getComputedStyle(box);
        if (css.overflowX === "visible" && css.overflowY === "visible") continue;
        const limit = box.getBoundingClientRect();
        left = Math.max(left, limit.left); right = Math.min(right, limit.right);
        top = Math.max(top, limit.top); bottom = Math.min(bottom, limit.bottom);
      }
      if (right - left < 0.5 || bottom - top < 0.5) continue;
      runs.push({
        id, text: text.slice(0, 48),
        owner: element.className || element.tagName.toLowerCase(),
        left, right, top, bottom,
      });
    }
  }
  const overlaps = [];
  for (let index = 0; index < runs.length; index += 1) {
    const a = runs[index];
    for (let other = index + 1; other < runs.length; other += 1) {
      const b = runs[other];
      if (a.id === b.id) continue;
      const width = Math.min(a.right, b.right) - Math.max(a.left, b.left);
      const height = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top);
      if (width > 0.5 && height > 0.5) {
        overlaps.push({ a: `${a.owner}: ${a.text}`, b: `${b.owner}: ${b.text}`,
          overlap: `${Math.round(width)}×${Math.round(height)}px` });
        if (overlaps.length >= 8) return overlaps;
      }
    }
  }
  return overlaps;
}
