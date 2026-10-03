import { useLayoutEffect, useMemo, useState, type CSSProperties, type RefObject } from "react";

import { folderHue } from "../../features/dock/FolderArt";

import { useAppearance } from "../../shared/theme/useAppearance";
import type { SwitcherItem } from "./switcherModel";
import { visibleFolderOf } from "./switcherFolderView";

/** One open folder's backdrop: its box around its tiles (and their labels), and a tile's radius. */
interface FolderFrame { id: string; x: number; y: number; width: number; height: number; radius: number }

/**
 * An open folder's backdrop (owner 2026-10-03, Discord's convention): a soft pill in the folder's
 * colour behind its head tile and its Spaces, following the pack's actual tile positions
 * (Horizon's arc, Pixel's skyline) with their labels inside; its ends take the tiles' own
 * radius, so round avatars and the group read as one shape. Each look sets its padding and
 * shape (styles/skins/switcher-folders.css).
 */
export function SwitcherFolderFrames({ root, items, open, currentId }: {
  root: RefObject<HTMLElement | null>; items: readonly SwitcherItem[]; open: ReadonlySet<string>; currentId: string | null;
}) {
  const { effective } = useAppearance();
  const [frames, setFrames] = useState<FolderFrame[]>([]);
  const membership = useMemo(() => JSON.stringify(items.map((item) => [item.id, visibleFolderOf(item, open),
    item.kind === "group" ? item.label : item.kind === "space" ? item.name : ""])), [items, open]);
  const hasOpen = items.some((item) => item.kind === "group" && open.has(item.folderId));
  useLayoutEffect(() => {
    const element = root.current;
    if (element === null || !hasOpen) { setFrames([]); return undefined; }
    let frame: number | null = null;
    let live = true;
    const publish = () => {
      frame = null;
      if (!live) return;
      const origin = element.getBoundingClientRect();
      const bounds = new Map<string, { left: number; right: number; top: number; bottom: number }>();
      const clips = new Map<string, DOMRect>();
      const radii = new Map<string, number>();
      for (const tile of element.querySelectorAll<HTMLElement>("button[data-folder-frame]")) {
        if (tile.getClientRects().length === 0 || getComputedStyle(tile).visibility === "hidden") continue;
        const id = tile.dataset.folderFrame!;
        const own = tile.getBoundingClientRect();
        if (!radii.has(id)) radii.set(id, Math.min(own.width, own.height) / 2);
        // A label hung under its tile (Horizon's captions) belongs inside the backdrop too.
        const label = tile.closest('[data-part="entry"]')?.querySelector<HTMLElement>(':scope > [data-part="label"]');
        const caption = label?.getBoundingClientRect();
        const box = caption === undefined || caption.width === 0 ? own : {
          left: Math.min(own.left, caption.left), right: Math.max(own.right, caption.right),
          top: Math.min(own.top, caption.top), bottom: Math.max(own.bottom, caption.bottom),
        };
        const scroller = tile.closest('[data-scroller]')?.getBoundingClientRect();
        const left = Math.max(box.left, scroller?.left ?? box.left);
        const right = Math.min(box.right, scroller?.right ?? box.right);
        const top = Math.max(box.top, scroller?.top ?? box.top);
        const bottom = Math.min(box.bottom, scroller?.bottom ?? box.bottom);
        if (right <= left || bottom <= top) continue;
        if (scroller !== undefined) clips.set(id, scroller);
        const previous = bounds.get(id);
        bounds.set(id, previous === undefined ? { left, right, top, bottom } : {
          left: Math.min(previous.left, left), right: Math.max(previous.right, right),
          top: Math.min(previous.top, top), bottom: Math.max(previous.bottom, bottom),
        });
      }
      const next = [...bounds].map(([id, box]) => {
        const clip = clips.get(id);
        const left = Math.max(box.left, clip?.left ?? -Infinity);
        const top = Math.max(box.top, clip?.top ?? -Infinity);
        const right = Math.min(box.right, clip?.right ?? Infinity);
        const bottom = Math.min(box.bottom, clip?.bottom ?? Infinity);
        return { id, x: left - origin.left, y: top - origin.top, width: right - left, height: bottom - top,
          radius: radii.get(id) ?? 0 };
      });
      setFrames((previous) => previous.length === next.length && previous.every((old, index) => {
        const value = next[index];
        return old.id === value.id && Math.abs(old.x - value.x) < 0.25 && Math.abs(old.y - value.y) < 0.25 &&
          Math.abs(old.width - value.width) < 0.25 && Math.abs(old.height - value.height) < 0.25 &&
          Math.abs(old.radius - value.radius) < 0.25;
      }) ? previous : next);
      // Follow finite item reorders/travel; ambient loops never keep this measurement running.
      if (element.getAnimations({ subtree: true }).some((animation) => animation.playState === "running" &&
        animation.effect?.getTiming().iterations !== Infinity)) frame = requestAnimationFrame(publish);
    };
    const schedule = () => { if (frame === null && live) frame = requestAnimationFrame(publish); };
    const resize = new ResizeObserver(schedule);
    resize.observe(element);
    const observeTiles = () => {
      for (const tile of element.querySelectorAll<HTMLElement>("button[data-folder-frame]")) resize.observe(tile);
      schedule();
    };
    const attributes = new MutationObserver((records) => {
      if (records.some((record) => !(record.target instanceof Element) ||
        record.target.closest('[data-scope="switcher-folder-frame"]') === null)) schedule();
    });
    attributes.observe(element, { subtree: true, attributes: true, attributeFilter: ["style", "class", "data-current", "data-far"] });
    const mount = new MutationObserver(observeTiles);
    mount.observe(element, { childList: true });
    element.addEventListener("scroll", schedule, true);
    observeTiles();
    return () => {
      live = false;
      if (frame !== null) cancelAnimationFrame(frame);
      resize.disconnect(); attributes.disconnect(); mount.disconnect();
      element.removeEventListener("scroll", schedule, true);
    };
  }, [root, membership, currentId, effective.look, hasOpen]);
  if (!hasOpen) return null;
  return (
    <span data-scope="switcher-folder-frame" data-part="root" aria-hidden="true"
      className="hub-has-scope hub-scope-switcher-folder-frame hub-has-part hub-part-root"
    >
      {frames.map((box) => <span key={box.id} data-scope="switcher-folder-frame" data-part="frame" data-folder-id={box.id}
        style={{ left: box.x, top: box.y, width: box.width, height: box.height,
          "--folder-hue": String(folderHue(box.id)), "--_tile-radius": `${box.radius}px` } as CSSProperties}
        className="hub-has-scope hub-scope-switcher-folder-frame hub-has-part hub-part-frame"
      />)}
    </span>
  );
}

export function folderControlId(accountId: string, folderId: string): string {
  return `dock-folder-${accountId}-${Array.from(folderId, (char) => char.codePointAt(0)!.toString(16)).join("-")}`;
}
