// One switcher item's behaviour (design-system 9.5), for skins: the host's
// bindings (roving tab stop, keys, activation, context menu, accessible
// name) plus the pointer intent and focus that prepare a Space's portal and
// the pointer gesture that makes a person a drag source into Canvases, as
// Dock contacts were. A skin renders `SwitcherProps.items` and spreads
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

import { useMessagesContactPointerSource } from "../targets/useMessagesContactPointerSource";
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
  onPrepare(item: SwitcherItem): void;
  onContextMenu(item: SwitcherItem, at: { x: number; y: number } | HTMLElement): void;
  itemProps(index: number): SwitcherItemBindings;
  /** The items the skin reported it could not fit (never the current Space). */
  hidden: ReadonlySet<number>;
  /** The skin reports the items it hides, after measuring; the same set again is ignored. */
  onOverflow(hidden: readonly number[]): void;
  /** The "More" item's bindings (a tab stop only while something is hidden). */
  moreProps(): SwitcherMoreBindings;
  /** The signed-in account (the person items' drag source). */
  accountId: string;
}

const NO_PEER = "";

/** Bindings for item `index`; call it once per item from the item's own component. */
export function useSwitcherItem(props: SwitcherProps, index: number): SwitcherItemBindings {
  const item = props.items[index];
  const base = props.itemProps(index);
  const latest = useRef({ props, item });
  latest.current = { props, item };
  const intent = useMemo(
    () =>
      createPrepareIntent(() => {
        const current = latest.current;
        if (current.item?.kind === "space") current.props.onPrepare(current.item);
      }),
    [],
  );
  useEffect(() => () => intent.dispose(), [intent]);

  const element = useRef<HTMLElement | null>(null);
  const person = item?.kind === "person" ? item.accountId : NO_PEER;
  const drag = useMessagesContactPointerSource(props.accountId, person, () => {
    const current = latest.current;
    if (current.item !== undefined) {
      current.props.onActivate(current.item, element.current?.getBoundingClientRect(), false);
    }
  });

  if (item === undefined) return base;
  const isPerson = item.kind === "person";
  const isSpace = item.kind === "space";
  return {
    ...base,
    ref(node) {
      element.current = node;
      base.ref(node);
    },
    onClick(event) {
      if (isPerson) drag.onClick();
      else base.onClick(event);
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
    onPointerDown(event) {
      if (isPerson) drag.onPointerDown(event as PointerEvent<HTMLButtonElement>);
      base.onPointerDown(event);
    },
    onPointerMove(event) {
      if (isPerson) drag.onPointerMove(event as PointerEvent<HTMLButtonElement>);
      base.onPointerMove(event);
    },
    onPointerUp(event) {
      if (isPerson) drag.onPointerUp(event as PointerEvent<HTMLButtonElement>);
      base.onPointerUp(event);
    },
    onPointerCancel(event) {
      if (isPerson) drag.onPointerCancel(event as PointerEvent<HTMLButtonElement>);
      base.onPointerCancel(event);
    },
    onLostPointerCapture(event) {
      if (isPerson) drag.onLostPointerCapture(event as PointerEvent<HTMLButtonElement>);
      base.onLostPointerCapture(event);
    },
  };
}
