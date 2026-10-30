// One switcher item's behaviour (design-system 9.5), for skins: the host's
// bindings (roving tab stop, keys, activation, context menu, accessible
// name) plus the pointer intent and focus that prepare a Space's portal
// from the item's own rectangle. A skin renders `SwitcherProps.items` and spreads
// `useSwitcherItem(props, index)` on each item's one focusable element; it
// never handles keys or pointer gestures itself.
//
// Overflow: a skin shows only whole items. It measures what fits (the
// current Space always does), reports the rest with `onOverflow`, marks them
// hidden, and renders one "More" item with `moreProps()`, which opens the
// menu of the hidden items and joins the roving tab stop.

import {
  useEffect,
  type DragEvent,
  type RefObject,
  useMemo,
  useRef,
  type KeyboardEvent,
  type MouseEvent,
  type PointerEvent,
} from "react";

import type { SwitcherItem } from "./switcherModel";
import { createPrepareIntent } from "./usePortalPrepare";
import type { SwitcherOrientation } from "./useSwitcherKeyboard";

export type SwitcherStatus = "loading" | "error" | "ready";

/** What a skin spreads on one item's focusable element. */
export interface SwitcherItemBindings {
  ref(element: HTMLElement | null): void;
  tabIndex: 0 | -1;
  "aria-label": string;
  "aria-current"?: "page";
  "aria-haspopup"?: "dialog";
  "aria-expanded"?: boolean;
  id?: string;
  "aria-describedby"?: string;
  "data-folder-frame"?: string;
  "data-switcher-item": string;
  "data-kind": SwitcherItem["kind"];
  "data-current"?: "";
  /** #36: join requests wait in this Space for the reader. */
  "data-join-requests"?: "";
  "data-dragging"?: "";
  /** A group item's focus-return target (`dock-folder:<id>`): the rename dialog returns focus to it. */
  "data-focus-target"?: string;
  onClick(event: MouseEvent<HTMLElement>): void;
  onKeyDown(event: KeyboardEvent<HTMLElement>): void;
  onFocus(): void;
  onContextMenu(event: MouseEvent<HTMLElement>): void;
  onPointerEnter(): void;
  onPointerLeave(): void;
  onPointerDown(event: PointerEvent<HTMLElement>): void;
  onPointerMove(event: PointerEvent<HTMLElement>): void;
  onPointerUp(event: PointerEvent<HTMLElement>): void;
  onPointerCancel(event: PointerEvent<HTMLElement>): void;
  onLostPointerCapture(event: PointerEvent<HTMLElement>): void;
  onDragStart(event: DragEvent<HTMLElement>): void;
}

/** The `SpaceSwitcher` slot's props (design-system 9.5, plan 5.6). */
export interface SwitcherProps {
  items: SwitcherItem[];
  /** The id of the item for the route on screen (`space:<id>`), which carries `aria-current`. */
  currentId: string | null;
  orientation: SwitcherOrientation;
  /** The landmark's name ("Spaces"). */
  label: string;
  /** The Space list query: skeleton items while loading, an alert item with Retry on error. */
  status: SwitcherStatus;
  /** Stable code of a failed Space-list read, for the shared error copy. */
  errorCode?: string | null;
  onRetry(): void;
  onActivate(item: SwitcherItem, origin: DOMRect | undefined, keyboard: boolean): void;
  /** Prepares a Space's portal from `origin`, the item's rectangle (the travel names the same one). */
  onPrepare(item: SwitcherItem, origin?: DOMRect): void;
  onContextMenu(item: SwitcherItem, at: { x: number; y: number } | HTMLElement): void;
  itemProps(index: number): SwitcherItemBindings;
  /** The signed-in account. */
  accountId: string;
}

/** Bindings for item `index`; call it once per item from the item's own component. */
export function useSwitcherItem(
  input: SwitcherProps | RefObject<SwitcherProps>, index: number,
): SwitcherItemBindings {
  const latest = useRef({ input, index });
  latest.current = { input, index };
  const read = () => {
    const source = latest.current.input;
    return "current" in source ? source.current : source;
  };
  const props = read(), item = props.items[index], base = props.itemProps(index);
  const current = () => read().itemProps(latest.current.index);
  const element = useRef<HTMLElement | null>(null);
  const intent = useMemo(() => createPrepareIntent(() => {
    const props = read(), item = props.items[latest.current.index];
    if (item?.kind === "space") props.onPrepare(item, element.current?.getBoundingClientRect());
  }), []);
  useEffect(() => () => intent.dispose(), [intent]);
  const isSpace = item?.kind === "space";
  return {
    ...base,
    ref(node) { element.current = node; (node === null ? base : current()).ref(node); },
    onClick(event) { current().onClick(event); },
    onKeyDown(event) { current().onKeyDown(event); },
    onContextMenu(event) { current().onContextMenu(event); },
    onFocus() { current().onFocus(); if (isSpace) intent.focus(); },
    onPointerEnter() { current().onPointerEnter(); if (isSpace) intent.pointerEnter(); },
    onPointerLeave() { current().onPointerLeave(); intent.pointerLeave(); },
    onPointerDown(event) { current().onPointerDown(event); },
    onPointerMove(event) { current().onPointerMove(event); },
    onPointerUp(event) { current().onPointerUp(event); },
    onPointerCancel(event) { current().onPointerCancel(event); },
    onLostPointerCapture(event) { current().onLostPointerCapture(event); },
    onDragStart(event) { current().onDragStart(event); },
  };
}
