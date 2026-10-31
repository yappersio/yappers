/** Crisp DOM outside the band; a bounded, coarse endpoint inside its 128px raster. */
export function pageSnapshot(root: HTMLElement) {
  const box = root.getBoundingClientRect();
  const zoom = Number(getComputedStyle(document.documentElement).zoom) || 1;
  const clone = root.cloneNode(true) as HTMLElement;
  clone.inert = true; clone.setAttribute("aria-hidden", "true");
  Object.assign(clone.style, { position: "absolute", inset: "0", margin: "0",
    width: `${box.width / zoom}px`, height: `${box.height / zoom}px` });
  const live = [root, ...root.querySelectorAll<HTMLElement>("*")];
  const copies = [clone, ...clone.querySelectorAll<HTMLElement>("*")];
  const raster = document.createElement("canvas"); raster.width = raster.height = 128;
  const paint = raster.getContext("2d")!;
  paint.scale(128 / box.width, 128 / box.height);
  paint.fillStyle = getComputedStyle(root).getPropertyValue("--hub-bg-window");
  paint.fillRect(0, 0, box.width, box.height);
  live.forEach((node, i) => {
    const copy = copies[i], rect = node.getBoundingClientRect(), style = getComputedStyle(node);
    if (node instanceof HTMLInputElement) (copy as HTMLInputElement).value = node.value;
    if (node instanceof HTMLTextAreaElement) (copy as HTMLTextAreaElement).value = node.value;
    if (node.scrollTop || node.scrollLeft) {
      // Restore after attachment: detached nodes have no scroll range yet.
      copy.dataset.snapshotScroll = `${node.scrollLeft},${node.scrollTop}`;
    }
    if (!rect.width || !rect.height || style.visibility === "hidden" || style.opacity === "0" ||
        rect.bottom < box.top || rect.top > box.bottom) return;
    const x = rect.x - box.x, y = rect.y - box.y;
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
  });
  return { clone, raster, box: new DOMRect(box.x / zoom, box.y / zoom,
    box.width / zoom, box.height / zoom) };
}
export function restoreSnapshot(clone: HTMLElement) {
  for (const node of clone.querySelectorAll<HTMLElement>("[data-snapshot-scroll]")) {
    const [left, top] = node.dataset.snapshotScroll!.split(",").map(Number);
    node.scrollLeft = left; node.scrollTop = top; delete node.dataset.snapshotScroll;
  }
}
