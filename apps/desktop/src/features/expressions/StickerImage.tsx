import { useEffect, useRef, useState, useSyncExternalStore, type CSSProperties } from "react";

import { readStickerWebp } from "./stickerWebp";

/** A sticker's object URL and, when it is animated, one loop's length. */
export interface StickerSource {
  url: string;
  /** One loop in ms for an animated sticker; `null` for a still one. */
  animationMs: number | null;
  width: number;
  height: number;
  /** The checked bytes, for "Add to my stickers". */
  bytes: Uint8Array;
}

/** An object URL for sticker `bytes` and what the UI needs to pause it. */
export function stickerSource(bytes: Uint8Array): StickerSource {
  const copy = new ArrayBuffer(bytes.byteLength);
  new Uint8Array(copy).set(bytes);
  const info = readStickerWebp(bytes);
  return {
    url: URL.createObjectURL(new Blob([copy], { type: "image/webp" })),
    animationMs: info !== null && info.frames > 1 ? Math.max(info.durationMs, 1) : null,
    width: info?.width ?? 0,
    height: info?.height ?? 0,
    bytes,
  };
}

// One observer for every animated sticker on screen, so a long timeline
// costs one observer, not one per row.
const watched = new Map<Element, (visible: boolean) => void>();
let observer: IntersectionObserver | null = null;

function watch(element: Element, onChange: (visible: boolean) => void): () => void {
  if (typeof IntersectionObserver === "undefined") {
    onChange(true);
    return () => {};
  }
  observer ??= new IntersectionObserver((entries) => {
    for (const entry of entries) watched.get(entry.target)?.(entry.isIntersecting);
  });
  watched.set(element, onChange);
  observer.observe(element);
  return () => {
    watched.delete(element);
    observer?.unobserve(element);
    // The last sticker gone: the observer goes too.
    if (watched.size === 0) {
      observer?.disconnect();
      observer = null;
    }
  };
}

function subscribeMotion(onChange: () => void): () => void {
  const query = window.matchMedia("(prefers-reduced-motion: reduce)");
  query.addEventListener("change", onChange);
  const attributes = new MutationObserver(onChange);
  attributes.observe(document.documentElement, { attributes: true, attributeFilter: ["data-hub-motion"] });
  return () => {
    query.removeEventListener("change", onChange);
    attributes.disconnect();
  };
}

/** Whether the system or the app's motion setting asks for less motion. */
export function stickerMotionReduced(): boolean {
  return document.documentElement.dataset.hubMotion === "reduced"
    || window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

/** The first frame of the animated image at `url`, as a still PNG URL. */
async function firstFrame(url: string): Promise<string | null> {
  const image = new Image();
  image.src = url;
  await image.decode();
  const canvas = document.createElement("canvas");
  canvas.width = image.naturalWidth;
  canvas.height = image.naturalHeight;
  canvas.getContext("2d")?.drawImage(image, 0, 0);
  return new Promise((resolve) => {
    canvas.toBlob((blob) => resolve(blob === null ? null : URL.createObjectURL(blob)), "image/png");
  });
}

/**
 * A sticker's picture. A still one is a plain image. An animated one plays
 * while it is on screen and motion is allowed; off screen it is an empty box
 * of the same size (nothing decodes), and under reduced motion (the system's
 * or the app's) it shows its first frame and plays one loop on hover or tap.
 */
export function StickerImage({
  source,
  alt,
}: {
  source: StickerSource;
  alt: string;
}) {
  const box = useRef<HTMLSpanElement>(null);
  const animated = source.animationMs !== null;
  const reduced = useSyncExternalStore(subscribeMotion, stickerMotionReduced, () => false);
  const [visible, setVisible] = useState(false);
  const [once, setOnce] = useState(false);
  const [poster, setPoster] = useState<string | null>(null);

  useEffect(() => {
    const element = box.current;
    if (!animated || element === null) return undefined;
    return watch(element, setVisible);
  }, [animated]);

  useEffect(() => {
    if (!animated || !reduced) return undefined;
    let live = true;
    let created: string | null = null;
    firstFrame(source.url)
      .then((url) => {
        created = url;
        if (live) setPoster(url);
        else if (url !== null) URL.revokeObjectURL(url);
      })
      .catch(() => {
        if (live) setPoster(null);
      });
    return () => {
      live = false;
      setPoster(null);
      if (created !== null) URL.revokeObjectURL(created);
    };
  }, [animated, reduced, source.url]);

  useEffect(() => {
    if (!once || source.animationMs === null) return undefined;
    const timer = window.setTimeout(() => setOnce(false), source.animationMs);
    return () => window.clearTimeout(timer);
  }, [once, source.animationMs]);

  if (!animated) return <img src={source.url} alt={alt} draggable={false} />;
  const playing = visible && (!reduced || once);
  const playOnce = () => {
    if (reduced && !once) setOnce(true);
  };
  const ratio = source.width > 0 && source.height > 0 ? `${source.width} / ${source.height}` : "1";
  return (
    <span
      ref={box}
      className="hub-sticker-image"
      data-state={playing ? "playing" : "paused"}
      style={{ "--hub-sticker-ratio": ratio } as CSSProperties}
      onPointerEnter={playOnce}
      onClick={playOnce}
    >
      {playing ? (
        <img src={source.url} alt={alt} draggable={false} />
      ) : visible && poster !== null ? (
        <img src={poster} alt={alt} draggable={false} />
      ) : (
        <span role="img" aria-label={alt} />
      )}
    </span>
  );
}
