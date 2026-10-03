// The window's own strip where the shell's title strip is absent (design-system
// 9.2, 9.4; plan 7.16): the whole-window route error, the activating screen
// and the pre-product frames (onboarding, startup, errors, finalization).
// With the native frame off, it keeps the window movable and closable: the
// bare drag backplate behind everything, the wordmark, the screen's own
// actions, then the window controls (which register the Alt+Space menu).
//
// The pre-product frames render it through `PreProductChrome`, a slot P10's
// `PreProductFrame` fills with `registerPreProductChrome` without editing
// `ShellGate`; until then the slot renders this strip.

import { useSyncExternalStore, type ComponentType, type ReactNode } from "react";

import { useDecor } from "../../shared/theme/decorSlots";
import { WindowControls } from "./WindowControls";

export interface WindowChromeStripProps {
  /** The screen's own actions (the pre-product frames' refresh), before the window controls. */
  actions?: ReactNode;
}

export function WindowChromeStrip({ actions }: WindowChromeStripProps) {
  const Wordmark = useDecor("Wordmark");
  return (
    <div data-scope="shell" data-part="window-strip" data-hub-chrome=""
      className="hub-has-scope hub-scope-shell hub-has-part hub-part-window-strip"
    >
      <div data-scope="shell" data-part="titlebar-drag" data-tauri-drag-region="" aria-hidden="true"
        className="hub-has-scope hub-scope-shell hub-has-part hub-part-titlebar-drag"
      />
      <span data-scope="shell" data-part="wordmark"
        className="hub-has-scope hub-scope-shell hub-has-part hub-part-wordmark"
      >
        <Wordmark size="md" />
      </span>
      {actions !== undefined && (
        <div data-scope="shell" data-part="window-strip-actions"
          className="hub-has-scope hub-scope-shell hub-has-part hub-part-window-strip-actions"
        >
          {actions}
        </div>
      )}
      <WindowControls />
    </div>
  );
}

let registered: ComponentType<WindowChromeStripProps> | null = null;
const listeners = new Set<() => void>();

/** Registers the pre-product frames' strip (P10's `PreProductFrame`); returns the unregistration. */
export function registerPreProductChrome(component: ComponentType<WindowChromeStripProps>): () => void {
  registered = component;
  for (const listener of listeners) listener();
  return () => {
    if (registered !== component) return;
    registered = null;
    for (const listener of listeners) listener();
  };
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** The strip of the pre-product frames: the registered one, else `WindowChromeStrip`. */
export function PreProductChrome(props: WindowChromeStripProps) {
  const Registered = useSyncExternalStore(
    subscribe,
    () => registered,
    () => registered,
  );
  const Strip = Registered ?? WindowChromeStrip;
  return <Strip {...props} />;
}
