// One dismissal authority (design-system 7.2). Every overlay registers here:
// dialogs, sheets, popovers, each menu of a menu tree, selects, comboboxes,
// tooltips, hover cards, the command palette and the Utility Layer's
// surfaces. Escape and outside presses go only to the top entry (a menu
// tree's outside press bubbles to the parents it is also outside of), the
// stack owns `inert` on the layer roots while a modal is open, and modal depth
// is what holds the experience switch (design-system 2.10).
//
// The stack listens only while it holds an entry: one capture-phase `keydown`
// on the window (Escape, and Tab kept inside the top modal: with everything
// below it inert, this is the whole focus trap) and one capture-phase
// `pointerdown` on the document (outside presses, detected on press so a drag
// that ends outside never dismisses). An empty stack has no listeners. A
// layer playing its exit stays counted for the switch gate but is no longer
// live: keys and presses go to the layer below it.
//
// The host is told when a layer opens and when it begins to close (its exit starts, else it is
// removed); the page's host plays the interface cues for that (test round 1, T47), except for
// tooltips, hover cards and comboboxes, and a confirmation (`alert`) opens with the warning.

import { useLayoutEffect, useRef } from "react";
import { useMobileLayer } from "../../../mobile/useMobileLayer";

import { uiSound, type UISoundEvent } from "../../../app/sounds/uiSounds";
import { isImeKey } from "../composite/sendMorphModel";
import { APP_ROOT_ID, getLayerRoots, LAYER_ROOT_NAMES, type LayerRootName } from "./useLayerRoot";

export type LayerKind =
  | "dialog"
  | "sheet"
  | "inspector"
  | "popover"
  | "hover-card"
  | "menu"
  | "context-menu"
  | "select"
  | "combobox"
  | "tooltip"
  | "palette";

export type LayerDismissReason = "escape" | "outside-press" | "scroll" | "freeze" | "lock";

/** The kinds the experience switch closes at Freeze (design-system 2.10 step 2). */
const FLOATING_KINDS: ReadonlySet<LayerKind> = new Set([
  "popover",
  "hover-card",
  "menu",
  "context-menu",
  "select",
  "combobox",
  "tooltip",
]);

/** The kinds that make no interface sound when they open or close: hover-driven or typed into. */
const SILENT_KINDS: ReadonlySet<LayerKind> = new Set(["hover-card", "combobox", "tooltip"]);

/** The interface cue of a layer opening or beginning to close, if it makes one. */
export function layerSound(
  change: "open" | "close",
  layer: Pick<LayerEntryOptions, "kind" | "alert">,
): UISoundEvent | null {
  if (SILENT_KINDS.has(layer.kind)) return null;
  if (change === "close") return "layerClose";
  return layer.alert === true ? "confirmOpen" : "layerOpen";
}

/** The roots that never become inert: the portal and switch layers, static textures, the live region. */
const NEVER_INERT: ReadonlySet<LayerRootName> = new Set(["transition", "texture", "announce"]);

/** The parts of an entry that may change while it is open. */
export interface LayerEntryState {
  /** Counts toward modal depth; the roots below it become inert (a sheet turns modal while dirty). */
  modal?: boolean;
  /** Outside presses dismiss the layer. Default: true for non-modal kinds except sheets and inspectors. */
  dismissOnOutsidePress?: boolean;
  /**
   * Playing its exit: no longer the live layer (Escape, outside presses and
   * the Tab trap skip it, and it keeps nothing inert), while modal depth
   * still counts it so a waiting experience switch starts after the exit.
   */
  closing?: boolean;
}

export interface LayerEntryOptions extends LayerEntryState {
  kind: LayerKind;
  /** A confirmation (an alert dialog): it opens with the warning cue instead of the open cue. */
  alert?: boolean;
  /** The layer's own surface: presses inside it are not outside presses; a modal's root stays live. */
  element(): Element | null;
  /** Further nodes that count as inside (the trigger, parts portaled elsewhere). */
  inside?(target: Node): boolean;
  /** Closes the layer; the owner decides how (state change, store action). */
  onDismiss(reason: LayerDismissReason): void;
  /**
   * Custom Escape handling instead of `onDismiss("escape")`. Returns whether
   * the key was handled; an unhandled Escape keeps travelling to the page.
   */
  onEscape?(event: KeyboardEvent): boolean;
  /** Escape and outside presses do nothing while this holds (async work in flight). */
  locked?(): boolean;
  /** Tooltips: every press closes it and passes on to the layer below. */
  transient?: boolean;
  /** The parent of a submenu: an outside press of both bubbles to it. */
  parent?: LayerHandle | null;
}

export interface LayerHandle {
  readonly id: number;
  readonly kind: LayerKind;
  /** The element that had focus when the layer opened. */
  readonly opener: HTMLElement | null;
  isTop(): boolean;
  isOpen(): boolean;
  /** Changes the entry's live state (modality, light dismiss, closing); inertness follows at once. */
  update(state: LayerEntryState): void;
  /** Removes the entry (idempotent). */
  remove(): void;
}

interface Entry {
  readonly handle: LayerHandle;
  options: LayerEntryOptions;
  /** The close was announced: the layer began its exit, or was removed. */
  closeAnnounced: boolean;
}

/** What the stack needs from the page; tests pass a fake. */
export interface LayerStackHost {
  /** Starts the two capture listeners; returns their removal. */
  listen(onKeyDown: (event: KeyboardEvent) => void, onPointerDown: (event: PointerEvent) => void): () => void;
  /** Makes every managed root inert except the one holding `live`; `live === null` clears inertness. */
  applyInert(live: Element | null): void;
  /** The focused element when a layer opens. */
  activeElement(): HTMLElement | null;
  /** The tabbable elements inside `element`, in order. */
  tabbables(element: Element): HTMLElement[];
  /** The layer root holding `element` (its floating children portal there too). */
  containerOf(element: Element): Element;
  /**
   * Whether `target` sits in a layer above every entry (the app lock screen): its keys and
   * presses never reach the stack, so no layer left open beneath it traps Tab or takes Escape.
   */
  aboveLayers?(target: EventTarget | null): boolean;
  /** A layer opened, or began to close (it starts its exit, or is removed without one). */
  announce?(change: "open" | "close", layer: Pick<LayerEntryOptions, "kind" | "alert">): void;
}

export interface LayerStack {
  push(options: LayerEntryOptions & { opener?: HTMLElement | null }): LayerHandle;
  /** The top live entry (layers playing their exit are skipped). */
  top(): LayerHandle | null;
  /** Open modals, closing ones included (the experience switch waits for their exits). */
  modalDepth(): number;
  size(): number;
  /**
   * Every open entry's kind and surface, bottom first, exits included: what a native child view
   * under the DOM (a mini app) must stay hidden for, since no layer can draw over it.
   */
  layers(): ReadonlyArray<{ kind: LayerKind; element(): Element | null }>;
  /** Closes every floating layer (menus, popovers, tooltips, hover cards, selects, comboboxes), top first. */
  closeFloating(reason: LayerDismissReason): void;
  /**
   * Asks every open layer to close, top first, whatever its kind (the app locked: nothing may
   * stay open behind the lock screen). A layer with work in flight decides for itself.
   */
  closeAll(reason: LayerDismissReason): void;
  /** Re-reads the modal elements (a portal attached one after its entry was pushed). */
  refresh(): void;
  /**
   * Whether the stack already used this press: it dismissed a layer, or it
   * landed in a floating layer above the modal. A dialog's backdrop ignores
   * such a press, so one scrim press closes only the select open over it.
   */
  consumedPress(event: Event): boolean;
  subscribe(listener: () => void): () => void;
}

export function createLayerStack(host: LayerStackHost): LayerStack {
  const entries: Entry[] = [];
  const listeners = new Set<() => void>();
  const consumed = new WeakSet<Event>();
  let nextId = 1;
  let stopListening: (() => void) | null = null;
  let inertLive: Element | null = null;

  function notify() {
    for (const listener of [...listeners]) listener();
  }

  function modalDepth() {
    let depth = 0;
    for (const entry of entries) if (entry.options.modal === true) depth += 1;
    return depth;
  }

  /** Entries that take keys and presses (every entry not playing its exit), top last. */
  function liveEntries(): Entry[] {
    return entries.filter((entry) => entry.options.closing !== true);
  }

  /** The top live modal whose element is attached (a lower one while the top's portal is still mounting). */
  function liveModal(): { entry: Entry; element: Element } | null {
    const live = liveEntries();
    for (let index = live.length - 1; index >= 0; index -= 1) {
      const entry = live[index]!;
      if (entry.options.modal !== true) continue;
      const element = entry.options.element();
      if (element !== null) return { entry, element };
    }
    return null;
  }

  function syncInert() {
    const live = liveModal()?.element ?? null;
    if (live === inertLive) return;
    inertLive = live;
    host.applyInert(live);
  }

  function syncListeners() {
    if (entries.length > 0 && stopListening === null) {
      stopListening = host.listen(handleKeyDown, handlePointerDown);
    } else if (entries.length === 0 && stopListening !== null) {
      stopListening();
      stopListening = null;
    }
  }

  function isInside(entry: Entry, target: Node): boolean {
    const element = entry.options.element();
    if (element !== null && element.contains(target)) return true;
    return entry.options.inside?.(target) ?? false;
  }

  function dismissesOnOutsidePress(options: LayerEntryOptions): boolean {
    if (options.dismissOnOutsidePress !== undefined) return options.dismissOnOutsidePress;
    return options.modal !== true && options.kind !== "sheet" && options.kind !== "inspector";
  }

  /**
   * Tab and Shift+Tab wrap inside the top live modal; focus found outside it
   * moves in. Focus in the modal's layer root but outside its surface, or in
   * a layer above it (a menu, a popover), is inside too: those child layers
   * handle their own Tab.
   */
  function trapTab(event: KeyboardEvent) {
    const modal = liveModal();
    if (modal === null) return;
    const { entry, element } = modal;
    const active = host.activeElement();
    const live = liveEntries();
    const above = live.slice(live.indexOf(entry) + 1);
    const inChild =
      active !== null &&
      !element.contains(active) &&
      (host.containerOf(element).contains(active) || above.some((layer) => isInside(layer, active)));
    if (inChild) return;
    const tabbables = host.tabbables(element);
    const first = tabbables[0];
    const last = tabbables.at(-1);
    if (first === undefined || last === undefined) {
      event.preventDefault();
      return;
    }
    const inside = active !== null && element.contains(active);
    if (!inside || (event.shiftKey ? active === first : active === last)) {
      event.preventDefault();
      (event.shiftKey ? (inside ? last : first) : first).focus();
    }
  }

  function handleKeyDown(event: KeyboardEvent) {
    if (host.aboveLayers?.(event.target) === true) return;
    if (event.key === "Tab" && !event.ctrlKey && !event.altKey && !event.metaKey) {
      trapTab(event);
      return;
    }
    if (event.key !== "Escape" || isImeKey(event)) return;
    const top = liveEntries().at(-1);
    if (top === undefined) return;
    if (top.options.locked?.() === true) {
      event.preventDefault();
      event.stopPropagation();
      return;
    }
    const handled =
      top.options.onEscape === undefined
        ? (top.options.onDismiss("escape"), true)
        : top.options.onEscape(event);
    if (!handled) return;
    event.preventDefault();
    event.stopPropagation();
  }

  function handlePointerDown(event: PointerEvent) {
    const target = event.target;
    if (!(target instanceof Node) || host.aboveLayers?.(target) === true) return;
    let bubbleFrom: Entry | null = null;
    for (const entry of liveEntries().reverse()) {
      if (!entry.handle.isOpen()) continue;
      if (entry.options.transient === true) {
        entry.options.onDismiss("outside-press");
        continue;
      }
      if (bubbleFrom !== null && entry.handle !== bubbleFrom.options.parent) return;
      if (isInside(entry, target)) {
        // A press inside a floating layer above a modal belongs to that layer.
        if (entry.options.modal !== true) consumed.add(event);
        return;
      }
      if (entry.options.locked?.() === true || !dismissesOnOutsidePress(entry.options)) return;
      entry.options.onDismiss("outside-press");
      consumed.add(event);
      if (entry.options.parent === null || entry.options.parent === undefined) return;
      bubbleFrom = entry;
    }
  }

  /** Tells the host once that a layer closes: when its exit starts, else when it goes. */
  function announceClose(entry: Entry) {
    if (entry.closeAnnounced) return;
    entry.closeAnnounced = true;
    host.announce?.("close", entry.options);
  }

  function remove(entry: Entry) {
    const index = entries.indexOf(entry);
    if (index === -1) return;
    announceClose(entry);
    entries.splice(index, 1);
    syncInert();
    syncListeners();
    notify();
  }

  return {
    push(options) {
      const id = nextId;
      nextId += 1;
      const opener = options.opener ?? host.activeElement();
      const entry: Entry = {
        options: { ...options },
        closeAnnounced: false,
        handle: {
          id,
          kind: options.kind,
          opener,
          isTop: () => liveEntries().at(-1) === entry,
          isOpen: () => entries.includes(entry),
          update(state) {
            if (!entries.includes(entry)) return;
            const keys = Object.keys(state) as (keyof LayerEntryState)[];
            if (keys.every((key) => entry.options[key] === state[key])) return;
            entry.options = { ...entry.options, ...state };
            if (entry.options.closing === true) announceClose(entry);
            syncInert();
            notify();
          },
          remove: () => remove(entry),
        },
      };
      entries.push(entry);
      host.announce?.("open", entry.options);
      syncInert();
      syncListeners();
      notify();
      return entry.handle;
    },
    top: () => liveEntries().at(-1)?.handle ?? null,
    modalDepth,
    size: () => entries.length,
    layers: () => entries.map((entry) => ({ kind: entry.options.kind, element: entry.options.element })),
    closeFloating(reason) {
      for (const entry of liveEntries().reverse()) {
        if (FLOATING_KINDS.has(entry.options.kind) && entry.handle.isOpen()) {
          entry.options.onDismiss(reason);
        }
      }
    },
    closeAll(reason) {
      for (const entry of liveEntries().reverse()) {
        if (entry.handle.isOpen()) entry.options.onDismiss(reason);
      }
    },
    refresh: syncInert,
    consumedPress: (event) => consumed.has(event),
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
}

const TABBABLE = [
  "a[href]",
  "button:not([disabled])",
  "input:not([disabled]):not([type='hidden'])",
  "select:not([disabled])",
  "textarea:not([disabled])",
  "[tabindex]",
  "[contenteditable='true']",
].join(",");

/** The roots a floating child of a modal portals into when that modal is not in a modal root. */
const IN_PAGE_FLOATING: ReadonlySet<string> = new Set(["floating", "tooltip", "drag"]);

/** The managed roots, by name: the app root and every layer root except the never-inert ones. */
function managedRoots(): [string, HTMLElement][] {
  const roots = getLayerRoots();
  const managed: [string, HTMLElement][] = [];
  const app = document.getElementById(APP_ROOT_ID);
  if (app !== null) managed.push(["app", app]);
  if (roots !== null) {
    for (const name of LAYER_ROOT_NAMES) if (!NEVER_INERT.has(name)) managed.push([name, roots[name]]);
  }
  return managed;
}

/** Elements inside the app root this module made inert around an in-page modal, to undo exactly those. */
const pageMarks = new Set<HTMLElement>();

/**
 * An in-page modal (an older frame rendered inside the app root) cannot make
 * its own root inert, so every sibling along its path up to the app root is
 * made inert instead; elements that were inert already are left alone.
 */
function markPageAround(live: Element | null, app: HTMLElement | null): void {
  for (const element of pageMarks) element.inert = false;
  pageMarks.clear();
  if (live === null || app === null || !app.contains(live)) return;
  for (let node: Element | null = live; node !== null && node !== app; node = node.parentElement) {
    for (const sibling of node.parentElement?.children ?? []) {
      if (sibling === node || !(sibling instanceof HTMLElement) || sibling.inert) continue;
      sibling.inert = true;
      pageMarks.add(sibling);
    }
  }
}

const browserHost: LayerStackHost = {
  listen(onKeyDown, onPointerDown) {
    window.addEventListener("keydown", onKeyDown, true);
    document.addEventListener("pointerdown", onPointerDown, true);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
      document.removeEventListener("pointerdown", onPointerDown, true);
    };
  },
  applyInert(live) {
    // One owner: the roots' inertness is only ever written here. A modal that
    // is not in a modal root (a sheet turned modal while dirty, or an older
    // feature frame in the app or floating root, not yet on HubDialog) keeps
    // the floating, tooltip and drag roots live: its menus, tooltips and the
    // text-editing menu portal there.
    const roots = managedRoots();
    const liveRoot = live === null ? undefined : roots.find(([, root]) => root.contains(live))?.[0];
    const inPage = liveRoot === "app" || liveRoot === "floating" || liveRoot === "sheet";
    for (const [name, root] of roots) {
      // Modal sheets have no inline notification sink. Their toast deck stays
      // interactive above the sheet; dialogs and in-page lock layers keep it inert.
      const sheetToast = liveRoot === "sheet" && name === "toast";
      root.inert = live !== null && !root.contains(live) && !(inPage && IN_PAGE_FLOATING.has(name)) && !sheetToast;
    }
    markPageAround(live, roots.find(([name]) => name === "app")?.[1] ?? null);
  },
  activeElement() {
    const active = document.activeElement;
    return active instanceof HTMLElement && active !== document.body ? active : null;
  },
  tabbables(element) {
    return [...element.querySelectorAll<HTMLElement>(TABBABLE)].filter(
      (candidate) =>
        candidate.tabIndex >= 0 &&
        candidate.closest("[inert], [aria-hidden='true']") === null &&
        candidate.getClientRects().length > 0,
    );
  },
  containerOf(element) {
    return element.closest("[data-hub-layer-root]") ?? element;
  },
  aboveLayers(target) {
    return target instanceof Element && (target.closest("[data-hub-lock-layer]") !== null ||
      (target.closest('[data-hub-layer-root="toast"]') !== null && target.closest("[inert]") === null));
  },
  announce(change, layer) {
    const sound = layerSound(change, layer);
    if (sound !== null) uiSound(sound);
  },
};

/** The app's one layer stack. */
export const layerStack: LayerStack = createLayerStack(browserHost);

/**
 * Moves focus back after a layer closes: to its opener while that is still
 * connected and usable. Focus already on a usable control stays there -- an
 * outside press on the composer or another input/button closes the panel
 * without pulling focus back (#221) -- while a stale inner layer preserves
 * focus restored elsewhere; otherwise use the owner's fallback, then the
 * route's `[data-route-focus-fallback]` (design-system 7.2, 8.3).
 */
export function returnFocus(opener: HTMLElement | null, fallback?: () => HTMLElement | null): void {
  const usable = (element: Element | null | undefined): boolean => {
    if (element === null || element === undefined || !element.isConnected ||
      element === document.body || element === document.documentElement ||
      element.hasAttribute("data-hub-layer-root") ||
      element.closest("[inert], [hidden], [aria-hidden='true']") !== null ||
      element.closest("[data-scope='dialog'][data-status='close'], " +
        "[data-scope='sheet'][data-status='close']") !== null ||
      element.matches(":disabled, [aria-disabled='true']") || element.getClientRects().length === 0) {
      return false;
    }
    const visibility = getComputedStyle(element).visibility;
    return visibility !== "hidden" && visibility !== "collapse";
  };
  // An outside press that focused a control of its own keeps it; Escape and the layer's own close
  // button leave focus on the closing surface, so the opener wins.
  if (usable(document.activeElement)) return;
  if (opener !== null && usable(opener)) {
    opener.focus({ preventScroll: true });
    return;
  }
  // The parent may have closed first and returned focus while this child's exit was playing.
  if (usable(document.activeElement)) return;
  const target = [fallback?.(), document.querySelector<HTMLElement>("[data-route-focus-fallback]")]
    .find((element): element is HTMLElement => element !== null && element !== undefined && usable(element));
  target?.focus({ preventScroll: true });
}

export interface UseLayerOptions extends LayerEntryOptions {
  /** Return focus to the opener (or the fallback) when the layer closes. Read at close time. */
  returnFocus?: boolean | (() => boolean);
  focusFallback?(): HTMLElement | null;
  /** Overrides the opener captured at open (a trigger that is known). */
  opener?: HTMLElement | null;
}

/**
 * Registers a layer while `open` holds. Callbacks are read through a ref, so
 * they always see the latest props. The opener is captured when the entry is
 * pushed, before the layer moves focus. Focus return runs after the entry is
 * gone (so the restored roots are no longer inert) and is cancelled when the
 * same layer registers again at once (StrictMode's second effect run).
 * `modal`, `dismissOnOutsidePress` and `closing` stay live: a change reaches
 * the stack without registering again.
 */
export function useLayer(open: boolean, options: UseLayerOptions): { current: LayerHandle | null } {
  const optionsRef = useRef(options);
  optionsRef.current = options;
  useMobileLayer(open && !options.closing && options.kind !== "tooltip" && options.kind !== "hover-card", () => {
    if (optionsRef.current.locked?.()) return false;
    optionsRef.current.onDismiss("escape");
  });
  const handleRef = useRef<LayerHandle | null>(null);
  const pendingReturn = useRef<{ cancelled: boolean } | null>(null);

  useLayoutEffect(() => {
    if (!open) return;
    if (pendingReturn.current !== null) pendingReturn.current.cancelled = true;
    const current = optionsRef.current;
    const handle = layerStack.push({
      kind: current.kind,
      alert: current.alert,
      modal: current.modal,
      opener: current.opener,
      parent: current.parent,
      transient: current.transient,
      dismissOnOutsidePress: current.dismissOnOutsidePress,
      closing: current.closing,
      element: () => optionsRef.current.element(),
      inside: (target) => optionsRef.current.inside?.(target) ?? false,
      onDismiss: (reason) => optionsRef.current.onDismiss(reason),
      onEscape:
        current.onEscape === undefined ? undefined : (event) => optionsRef.current.onEscape?.(event) ?? false,
      locked: () => optionsRef.current.locked?.() ?? false,
    });
    handleRef.current = handle;
    return () => {
      handle.remove();
      if (handleRef.current === handle) handleRef.current = null;
      const wanted = optionsRef.current.returnFocus;
      if (!(typeof wanted === "function" ? wanted() : wanted === true)) return;
      const pending = { cancelled: false };
      pendingReturn.current = pending;
      queueMicrotask(() => {
        if (pending.cancelled) return;
        returnFocus(handle.opener, optionsRef.current.focusFallback);
      });
    };
    // The entry's kind and nesting are fixed for one opening; callbacks go through the ref.
  }, [open]);

  const { modal, dismissOnOutsidePress, closing } = options;
  useLayoutEffect(() => {
    handleRef.current?.update({ modal, dismissOnOutsidePress, closing });
  }, [modal, dismissOnOutsidePress, closing]);

  return handleRef;
}
