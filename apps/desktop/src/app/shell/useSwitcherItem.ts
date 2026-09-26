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
  "data-switcher-item": string;
  "data-kind": SwitcherItem["kind"];
  "data-current"?: "";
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
}

/** What a skin spreads on its "More" item. */
export interface SwitcherMoreBindings {
  ref(element: HTMLElement | null): void;
  tabIndex: 0 | -1;
  "aria-label": string;
  "aria-haspopup": "menu";
  "aria-expanded": boolean;
  "data-switcher-more": "";
  onClick(event: MouseEvent<HTMLElement>): void;
  onKeyDown(event: KeyboardEvent<HTMLElement>): void;
  onFocus(): void;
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
  onRetry(): void;
  onActivate(item: SwitcherItem, origin: DOMRect | undefined, keyboard: boolean): void;
  /** Prepares a Space's portal from `origin`, the item's rectangle (the travel names the same one). */
  onPrepare(item: SwitcherItem, origin?: DOMRect): void;
  onContextMenu(item: SwitcherItem, at: { x: number; y: number } | HTMLElement): void;
  itemProps(index: number): SwitcherItemBindings;
  /** The items the skin reported it could not fit (never the current Space). */
  hidden: ReadonlySet<number>;
  /** The skin reports the items it hides, after measuring; the same set again is ignored. */
  onOverflow(hidden: readonly number[]): void;
  /** The "More" item's bindings (a tab stop only while something is hidden). */
  moreProps(): SwitcherMoreBindings;
  /** The signed-in account. */
  accountId: string;
}

/** Bindings for item `index`; call it once per item from the item's own component. */
export function useSwitcherItem(props: SwitcherProps, index: number): SwitcherItemBindings {
  const item = props.items[index];
  const base = props.itemProps(index);
  const element = useRef<HTMLElement | null>(null);
  const latest = useRef({ props, item });
  latest.current = { props, item };
  // The prepared portal starts from the item's own rectangle, the one the
  // travel will name, so the preparation is reused (not rebuilt) on click.
  const intent = useMemo(
    () =>
      createPrepareIntent(() => {
        const current = latest.current;
        if (current.item?.kind === "space") {
          current.props.onPrepare(current.item, element.current?.getBoundingClientRect());
        }
      }),
    [],
  );
  useEffect(() => () => intent.dispose(), [intent]);

  if (item === undefined) return base;
  const isSpace = item.kind === "space";
  return {
    ...base,
    ref(node) {
      element.current = node;
      base.ref(node);
    },
    onFocus() {
      base.onFocus();
      if (isSpace) intent.focus();
    },
    onPointerEnter() {
      base.onPointerEnter();
      if (isSpace) intent.pointerEnter();
    },
    onPointerLeave() {
      base.onPointerLeave();
      intent.pointerLeave();
    },
  };
}
