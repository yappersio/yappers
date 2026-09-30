// A composer's side of dropping files on the window (test round 1, B4). The conversation the composer
// belongs to (its timeline and the composer alike) is the drop zone: a file dragged over it lights
// the overlay, and one let go over it is handed to `onDrop`. Where a drop lands is asked of the page
// (what is under the pointer), so a dialog open over the conversation takes the drop away from it.
// Any number of composers may listen; each answers only for the zone under the pointer.

import { useEffect, useRef, useState } from "react";

import { subscribeFileDrops, type FileDropEvent } from "../../bridge/fileDropBridge";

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
  onDrop,
}: {
  /** The element that is the drop zone, read when an event arrives. */
  zone(): HTMLElement | null;
  /** Files were let go over the zone. */
  onDrop(paths: string[]): void;
}): FileDropView {
  const [view, setView] = useState<FileDropView>(NOT_OVER);
  const latest = useRef({ zone, onDrop });
  latest.current = { zone, onDrop };
  const state = useRef<DropState>(NO_DROP);

  useEffect(() => {
    return subscribeFileDrops((event: FileDropEvent) => {
      const element = latest.current.zone();
      let inside = false;
      if (element !== null && event.type !== "leave") {
        const point = pagePoint(event.position, window.devicePixelRatio);
        const under = document.elementFromPoint(point.x, point.y);
        inside = under !== null && element.contains(under);
      }
      const next = nextDropState(state.current, event, inside);
      const before = state.current;
      state.current = next.state;
      if (next.state.over !== before.over || next.state.count !== before.count) {
        setView(
          next.state.over && element !== null
            ? { ...next.state, rect: boxOf(element) }
            : { ...next.state, rect: null },
        );
      }
      if (next.dropped !== null) latest.current.onDrop(next.dropped);
    });
  }, []);

  return view;
}

function boxOf(element: HTMLElement): DropRect {
  const box = element.getBoundingClientRect();
  return { left: box.left, top: box.top, width: box.width, height: box.height };
}
