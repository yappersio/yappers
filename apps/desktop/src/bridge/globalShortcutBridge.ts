import { BridgeValidationError } from "./commandErrors";
// System-wide keyboard shortcut bridge (plan slice V9): wraps
// `@tauri-apps/plugin-global-shortcut`, which the desktop registers on
// desktop targets only (`src-tauri/src/lib.rs`) with just its `register` and
// `unregister` commands allowed (`capabilities/main.json`). Push-to-talk is
// its one user: the handler hears the key go down and come back up while any
// app is focused. A key another app already holds, or one the platform
// cannot register, rejects `registerGlobalShortcut`.

import { register, unregister } from "@tauri-apps/plugin-global-shortcut";
import { isMobileRuntime } from "../shared/platform/mobileRuntime";

export type GlobalShortcutState = "pressed" | "released";

/** Registers `accelerator` (modifiers and a key code joined by `+`, as `scopedVoiceAccelerator` builds it) and hands on each press and release. */
export async function registerGlobalShortcut(
  accelerator: string,
  onEvent: (state: GlobalShortcutState) => void,
): Promise<void> {
  if (isMobileRuntime()) throw new BridgeValidationError("Global shortcuts are unavailable on mobile");
  // A registration this app left behind -- a reloaded window's, whose handler
  // is gone -- would refuse the new one; the app can only ever release its own.
  await unregister(accelerator).catch(() => {});
  await register(accelerator, (event) => {
    onEvent(event.state === "Pressed" ? "pressed" : "released");
  });
}

export async function unregisterGlobalShortcut(accelerator: string): Promise<void> {
  if (isMobileRuntime()) throw new BridgeValidationError("Global shortcuts are unavailable on mobile");
  await unregister(accelerator);
}
