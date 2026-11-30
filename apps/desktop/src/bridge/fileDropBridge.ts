// The operating system's file drops (test round 1, B4), where a window leaves Tauri's
// `dragDropEnabled` on. The main window turns it off so HTML5 drops (text included) reach the
// webview; a window that keeps it on has Tauri take a file dragged over it from the webview and
// report it as four events instead: `tauri://drag-enter` (the paths, where the pointer is),
// `drag-over` (where it is now), `drag-drop` (the paths, where they were let go) and
// `drag-leave`. The positions are physical pixels of the window. Any number of composers may
// listen; the native listeners are registered once, while at least one listens, and released with
// the last.

import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { isMobileRuntime } from "../shared/platform/mobileRuntime";

/** Where the pointer is, in physical pixels of the window. */
export interface DropPosition {
  x: number;
  y: number;
}

export type FileDropEvent =
  | { type: "enter"; paths: string[]; position: DropPosition }
  | { type: "over"; position: DropPosition }
  | { type: "drop"; paths: string[]; position: DropPosition }
  | { type: "leave" };

export type FileDropListener = (event: FileDropEvent) => void;

export const DRAG_ENTER_EVENT = "tauri://drag-enter";
export const DRAG_OVER_EVENT = "tauri://drag-over";
export const DRAG_DROP_EVENT = "tauri://drag-drop";
export const DRAG_LEAVE_EVENT = "tauri://drag-leave";

function readPosition(value: unknown): DropPosition | null {
  if (typeof value !== "object" || value === null) return null;
  const { x, y } = value as { x?: unknown; y?: unknown };
  return typeof x === "number" && typeof y === "number" && Number.isFinite(x) && Number.isFinite(y) ? { x, y } : null;
}

function readPaths(value: unknown): string[] | null {
  return Array.isArray(value) && value.every((path) => typeof path === "string" && path.length > 0)
    ? (value as string[])
    : null;
}

/** An event's payload as a `FileDropEvent`, or null for one that is not shaped as Tauri shapes them. */
export function readDropEvent(type: FileDropEvent["type"], payload: unknown): FileDropEvent | null {
  if (type === "leave") return { type };
  const body =
    typeof payload === "object" && payload !== null
      ? (payload as { paths?: unknown; position?: unknown })
      : {};
  const position = readPosition(body.position);
  if (position === null) return null;
  if (type === "over") return { type, position };
  const paths = readPaths(body.paths);
  return paths === null ? null : { type, paths, position };
}

const listeners = new Set<FileDropListener>();
let native: Promise<UnlistenFn[]> | null = null;

function startListening(): Promise<UnlistenFn[]> {
  const attach = (name: string, type: FileDropEvent["type"]) =>
    listen<unknown>(name, (event) => {
      const parsed = readDropEvent(type, event.payload);
      if (parsed === null) return;
      for (const listener of [...listeners]) listener(parsed);
    });
  // Without the event channel (a test, a browser preview) there is nothing to hear.
  return Promise.all([
    attach(DRAG_ENTER_EVENT, "enter"),
    attach(DRAG_OVER_EVENT, "over"),
    attach(DRAG_DROP_EVENT, "drop"),
    attach(DRAG_LEAVE_EVENT, "leave"),
  ]).catch(() => []);
}

/** Hears every file drag over the window until the returned function is called. */
export function subscribeFileDrops(listener: FileDropListener): () => void {
  if (isMobileRuntime()) return () => undefined;
  listeners.add(listener);
  native ??= startListening();
  return () => {
    if (!listeners.delete(listener) || listeners.size > 0) return;
    const stopping = native;
    native = null;
    void stopping?.then((stops) => {
      for (const stop of stops) stop();
    });
  };
}
