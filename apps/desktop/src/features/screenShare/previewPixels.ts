import { PREVIEW_HEIGHT, PREVIEW_WIDTH, type NativePreview } from "../../bridge/screenShareBridge";

/** A hidden or unmounted tile must never paint a late reply. A system
 * picker with no image needs only one read for its committed source. */
export function followPreview(
  read: () => Promise<NativePreview>,
  show: (preview: NativePreview | null) => void,
  repeat: boolean,
  page: EventTarget & { hidden: boolean } = document,
): () => void {
  let stopped = false;
  let pending = false;
  let revision = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const pull = async () => {
    if (stopped || pending || page.hidden) return;
    pending = true;
    const requested = revision;
    try {
      const preview = await read();
      if (!stopped && !page.hidden && requested === revision) show(preview);
    } catch {
      if (!stopped && requested === revision) show(null);
    } finally {
      pending = false;
      if (!stopped && !page.hidden) {
        if (requested !== revision) void pull();
        else if (repeat) timer = setTimeout(pull, 1_000);
      }
    }
  };
  const visibility = () => {
    revision++;
    clearTimeout(timer);
    if (page.hidden) show(null);
    else void pull();
  };
  page.addEventListener("visibilitychange", visibility);
  void pull();
  return () => {
    stopped = true;
    clearTimeout(timer);
    page.removeEventListener("visibilitychange", visibility);
  };
}

/** The native GPU converter writes studio-range BT.709 with one interleaved
 * U,V pair per 2×2 block. An empty black swapchain stays on the source card. */
export function previewPixels(bytes: Uint8Array): Uint8ClampedArray | null {
  const plane = PREVIEW_WIDTH * PREVIEW_HEIGHT;
  if (bytes.length !== plane * 3 / 2 || !bytes.subarray(0, plane).some(y => y > 20)) return null;
  const rgba = new Uint8ClampedArray(plane * 4);
  for (let row = 0; row < PREVIEW_HEIGHT; row++) {
    const chroma = plane + (row >> 1) * PREVIEW_WIDTH;
    for (let column = 0; column < PREVIEW_WIDTH; column++) {
      const index = row * PREVIEW_WIDTH + column;
      const y = (bytes[index] - 16) * (255 / 219);
      const u = bytes[chroma + (column & ~1)] - 128;
      const v = bytes[chroma + (column & ~1) + 1] - 128;
      rgba[index * 4] = y + 1.793 * v;
      rgba[index * 4 + 1] = y - 0.213 * u - 0.533 * v;
      rgba[index * 4 + 2] = y + 2.112 * u;
      rgba[index * 4 + 3] = 255;
    }
  }
  return rgba;
}
