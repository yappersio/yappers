// The raster pipeline (design-system 11.11, 5.3.3 T7). A generator's SVG
// string becomes a `blob:` URL (the CSP allows `blob:` images, never
// `data:`), decoded by an `<img>` off the critical path. Small art is shown
// as that image; world-sized art is turned into a sized `ImageBitmap` at
// idle for the texture cache and the effects worker. App assets always load
// through `<img>` (the CSP blocks `fetch()` of them).
//
// Generators may return a root with a viewBox only (the form of 11.6, with
// `preserveAspectRatio="xMidYMid slice"`): `rasterizeSvg` sizes the root to
// the requested box itself, so the aspect rule applies to the real box.

/** A `blob:` URL for an SVG string; the caller revokes it (the art caches do). */
export function svgUrl(svg: string): string {
  return URL.createObjectURL(new Blob([svg], { type: "image/svg+xml" }));
}

export function revokeUrl(url: string): void {
  URL.revokeObjectURL(url);
}

/** Loads and decodes an image; rejects when it cannot decode. */
export async function decodeImage(src: string): Promise<HTMLImageElement> {
  const image = new Image();
  image.decoding = "async";
  image.src = src;
  await image.decode();
  return image;
}

const ROOT_TAG = /<svg\b[^>]*>/i;
const ROOT_SIZE = /\s(?:width|height)\s*=\s*(?:"[^"]*"|'[^']*')/gi;

function rootAttribute(tag: string, name: "width" | "height" | "viewBox"): string | null {
  const match = new RegExp(`\\s${name}\\s*=\\s*(?:"([^"]*)"|'([^']*)')`, "i").exec(tag);
  return match === null ? null : (match[1] ?? match[2]);
}

/**
 * The SVG with its root sized to `width` x `height`, so the browser renders
 * it at that box and `preserveAspectRatio` (slice or meet) applies to it. An
 * SVG with only a viewBox would otherwise decode at a small default size,
 * and resizing that bitmap blurs or clears it. A root with a size but no
 * viewBox gets one from that size first, so it scales instead of cropping.
 */
export function sizeSvgRoot(svg: string, width: number, height: number): string {
  const match = ROOT_TAG.exec(svg);
  if (match === null) throw new Error("not an SVG document");
  const tag = match[0];
  let root = tag.replace(ROOT_SIZE, "").replace(/\s*\/?>$/, "");
  if (rootAttribute(tag, "viewBox") === null) {
    const w = Number.parseFloat(rootAttribute(tag, "width") ?? "");
    const h = Number.parseFloat(rootAttribute(tag, "height") ?? "");
    if (Number.isFinite(w) && Number.isFinite(h) && w > 0 && h > 0) root += ` viewBox="0 0 ${w} ${h}"`;
  }
  const sized = `${root} width="${width}" height="${height}">`;
  return svg.slice(0, match.index) + sized + svg.slice(match.index + tag.length);
}

/**
 * Rasterises an SVG string at `width` x `height` device pixels: the root is
 * sized to that box (`sizeSvgRoot`), decoded, and taken as a bitmap at its
 * natural size. A decode at any other size is an error, never a cached
 * wrong picture.
 */
export async function rasterizeSvg(svg: string, width: number, height: number): Promise<ImageBitmap> {
  const w = Math.max(1, Math.round(width));
  const h = Math.max(1, Math.round(height));
  const url = svgUrl(sizeSvgRoot(svg, w, h));
  try {
    const image = await decodeImage(url);
    if (image.naturalWidth !== w || image.naturalHeight !== h) {
      throw new Error(`SVG decoded at ${image.naturalWidth}x${image.naturalHeight}, not ${w}x${h}`);
    }
    return await createImageBitmap(image);
  } finally {
    revokeUrl(url);
  }
}
