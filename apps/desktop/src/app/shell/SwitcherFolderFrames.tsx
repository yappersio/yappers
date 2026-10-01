import { useLayoutEffect, useMemo, useState, type RefObject } from "react";

import { useAppearance } from "../../shared/theme/useAppearance";
import type { SwitcherItem } from "./switcherModel";
import { visibleFolderOf } from "./switcherFolderView";

interface FolderFrame { id: string; x: number; y: number; width: number; height: number }

/** A frame follows the pack's actual tile positions, including Horizon's arc and Pixel's skyline. */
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
      for (const tile of element.querySelectorAll<HTMLElement>("button[data-folder-frame]")) {
        if (tile.getClientRects().length === 0 || getComputedStyle(tile).visibility === "hidden") continue;
        const id = tile.dataset.folderFrame!;
        const box = tile.getBoundingClientRect();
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
        const left = Math.max(box.left - 3, clip?.left ?? -Infinity);
        const top = Math.max(box.top - 3, clip?.top ?? -Infinity);
        const right = Math.min(box.right + 3, clip?.right ?? Infinity);
        const bottom = Math.min(box.bottom + 3, clip?.bottom ?? Infinity);
        return { id, x: left - origin.left, y: top - origin.top, width: right - left, height: bottom - top };
      });
      setFrames((previous) => previous.length === next.length && previous.every((old, index) => {
        const value = next[index];
        return old.id === value.id && Math.abs(old.x - value.x) < 0.25 && Math.abs(old.y - value.y) < 0.25 &&
          Math.abs(old.width - value.width) < 0.25 && Math.abs(old.height - value.height) < 0.25;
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
    <span data-scope="switcher-folder-frame" data-part="root" aria-hidden="true">
      {frames.map((box) => <span key={box.id} data-scope="switcher-folder-frame" data-part="frame" data-folder-id={box.id}
        style={{ left: box.x, top: box.y, width: box.width, height: box.height }} />)}
    </span>
  );
}

export function folderControlId(accountId: string, folderId: string): string {
  return `dock-folder-${accountId}-${Array.from(folderId, (char) => char.codePointAt(0)!.toString(16)).join("-")}`;
}
