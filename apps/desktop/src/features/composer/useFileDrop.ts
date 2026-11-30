// A composer's side of dropping files on the window. The conversation the composer belongs to (its
// timeline and the composer alike) is the drop zone: files dragged over it light the overlay, and
// those let go over it are handed to `onDrop` (HTML5 drops, the route wherever the window leaves
// native drag-drop off so text can reach the page) or `onDropPaths` (the native path-based events,
// where a window still sends them). Any number of composers may listen; each answers only for the
// zone under the pointer. Text drops never light this overlay: the composer itself takes them.

import { useEffect, useRef, useState } from "react";

import { subscribeFileDrops, type FileDropEvent } from "../../bridge/fileDropBridge";
import { dragHasFiles } from "../../shared/ui/composite/composerDropModel";

import { NO_DROP, nextDropState, pagePoint, type DropState } from "./dropModel";

/** The zone's box on the page, in CSS pixels. */
export interface DropRect {
  left: number;
  top: number;
  width: number;
  height: number;
}

export interface FileDropView extends DropState {
  /** Where the overlay goes while `over`. */
  rect: DropRect | null;
}

const NOT_OVER: FileDropView = { ...NO_DROP, rect: null };

export function useFileDrop({
  zone,
  enabled = true,
  onDrop,
  onDropPaths,
}: {
  /** The element that is the drop zone, read when an event arrives. */
  zone(): HTMLElement | null;
  /** `false` while the composer may not take files (a read-only channel, a locked app). */
  enabled?: boolean;
  /** HTML5 drops: the files let go over the zone. */
  onDrop(files: File[]): void;
  /** Native drops: the paths let go over the zone, where the window sends them. */
  onDropPaths?(paths: string[]): void;
}): FileDropView {
  const [view, setView] = useState<FileDropView>(NOT_OVER);
  const latest = useRef({ zone, onDrop, onDropPaths });
  latest.current = { zone, onDrop, onDropPaths };
  const state = useRef<DropState>(NO_DROP);

  useEffect(() => {
    if (!enabled) {
      state.current = NO_DROP;
      setView(NOT_OVER);
      return undefined;
    }
    const element = latest.current.zone();
    if (element === null) return undefined;

    // The native, path-based events, for a window that still enables Tauri's file drop.
    const stopNative = subscribeFileDrops((event: FileDropEvent) => {
      const current = latest.current.zone();
      let inside = false;
      if (current !== null && event.type !== "leave") {
        const point = pagePoint(event.position, window.devicePixelRatio);
        const under = document.elementFromPoint(point.x, point.y);
        inside = under !== null && current.contains(under);
      }
      const next = nextDropState(state.current, event, inside);
      const before = state.current;
      state.current = next.state;
      if (next.state.over !== before.over || next.state.count !== before.count) {
        setView(
          next.state.over && current !== null
            ? { ...next.state, rect: boxOf(current) }
            : { ...next.state, rect: null },
        );
      }
      if (next.dropped !== null) latest.current.onDropPaths?.(next.dropped);
    });

    // The HTML5 events: the route for text drops and the one file drops take where the window
    // replaced its native handler with the webview's.
    let depth = 0;
    const hasFiles = (event: DragEvent) =>
      event.dataTransfer !== null && dragHasFiles(event.dataTransfer);
    const publish = (over: boolean, count: number) => {
      setView(over
        ? { over: true, count, rect: boxOf(element) }
        : { ...NO_DROP, rect: null });
    };
    const enter = (event: DragEvent) => {
      if (!hasFiles(event)) return;
      event.preventDefault();
      depth += 1;
      const count = event.dataTransfer?.items.length ?? 0;
      publish(true, count);
    };
    const over = (event: DragEvent) => {
      if (!hasFiles(event)) return;
      event.preventDefault();
      if (event.dataTransfer !== null) event.dataTransfer.dropEffect = "copy";
    };
    const leave = (event: DragEvent) => {
      if (!hasFiles(event)) return;
      depth = Math.max(0, depth - 1);
      const next = event.relatedTarget;
      if (depth === 0 || (next instanceof Node && !element.contains(next))) {
        depth = 0;
        publish(false, 0);
      }
    };
    const drop = (event: DragEvent) => {
      if (!hasFiles(event)) return;
      event.preventDefault();
      depth = 0;
      publish(false, 0);
      const files = event.dataTransfer === null ? [] : Array.from(event.dataTransfer.files);
      if (files.length > 0) latest.current.onDrop(files);
    };
    element.addEventListener("dragenter", enter);
    element.addEventListener("dragover", over);
    element.addEventListener("dragleave", leave);
    element.addEventListener("drop", drop);
    return () => {
      stopNative();
      element.removeEventListener("dragenter", enter);
      element.removeEventListener("dragover", over);
      element.removeEventListener("dragleave", leave);
      element.removeEventListener("drop", drop);
    };
  }, [enabled]);

  return view;
}

function boxOf(element: HTMLElement): DropRect {
  const box = element.getBoundingClientRect();
  return { left: box.left, top: box.top, width: box.width, height: box.height };
}
