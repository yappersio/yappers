// Push-to-talk's key handling (plan slice V9). While this device is in a
// voice channel with push-to-talk on, holding the bound key holds the
// transmit gate open and letting it go closes it. The key is heard in the
// window through its own key events, and, when the user asks for it, while
// any app is focused through a global shortcut. A global shortcut that
// cannot be registered -- another app holds the key, or the platform refuses
// it -- leaves the in-window key working and reports `failed`, so the UI can
// say so.
//
// Both sources feed one gate: it opens when the first source holds and
// closes when the last one lets go, so a platform that delivers the key to
// both never sends a second hold or an early release. A window that loses
// focus lets its own hold go, so a key released elsewhere never leaves the
// gate stuck open. A phone has no key to hold: its on-screen button is a
// third source (`screen`, #30), let go with the window's focus too.
// Dependencies are injected, like
// `createScopedInvalidationOwner`'s, so the logic runs under test without a
// window or the plugin.

import type { GlobalShortcutState } from "../../bridge/globalShortcutBridge";

import {
  DEFAULT_SCOPED_VOICE_KEY_BINDING,
  sameScopedVoiceBinding,
  scopedVoiceAccelerator,
  scopedVoiceBindingMatches,
  type ScopedVoiceKeyBinding,
} from "./scopedVoiceKeyBinding";

export type ScopedVoiceGlobalShortcutStatus = "inactive" | "registered" | "failed";

export interface ScopedVoicePushToTalkConfig {
  /** Whether this device is in a voice channel with push-to-talk on. */
  active: boolean;
  binding: ScopedVoiceKeyBinding;
  /** Whether the key should also work while another app is focused. */
  global: boolean;
}

/** The window, or a test's stand-in for it. */
export interface ScopedVoiceKeyTarget {
  addEventListener(type: string, listener: (event: Event) => void): void;
  removeEventListener(type: string, listener: (event: Event) => void): void;
}

export interface ScopedVoicePushToTalkDependencies {
  keyTarget: ScopedVoiceKeyTarget;
  registerGlobal(accelerator: string, onEvent: (state: GlobalShortcutState) => void): Promise<void>;
  unregisterGlobal(accelerator: string): Promise<void>;
  /** Holds the gate open (`true`) or closes it (`false`). */
  setTransmit(held: boolean): void;
  onGlobalStatus(status: ScopedVoiceGlobalShortcutStatus): void;
}

export interface ScopedVoicePushToTalk {
  configure(config: ScopedVoicePushToTalkConfig): void;
  /** The on-screen button is held (`true`) or let go (`false`). */
  screen(held: boolean): void;
  dispose(): void;
}

type HoldSource = "window" | "global" | "screen";

export function createScopedVoicePushToTalk(
  dependencies: ScopedVoicePushToTalkDependencies,
): ScopedVoicePushToTalk {
  let config: ScopedVoicePushToTalkConfig = {
    active: false,
    binding: DEFAULT_SCOPED_VOICE_KEY_BINDING,
    global: false,
  };
  let listening = false;
  const held = new Set<HoldSource>();
  // The accelerator this controller registered or is registering, whether
  // the registration completed, and a generation that tells a late
  // registration result or shortcut event from the current one.
  let globalAccelerator: string | null = null;
  let globalRegistered = false;
  let globalGeneration = 0;

  function hold(source: HoldSource) {
    if (!config.active || held.has(source)) return;
    held.add(source);
    if (held.size === 1) dependencies.setTransmit(true);
  }

  function release(source: HoldSource) {
    if (!held.delete(source)) return;
    if (held.size === 0) dependencies.setTransmit(false);
  }

  function releaseAll() {
    if (held.size === 0) return;
    held.clear();
    dependencies.setTransmit(false);
  }

  function handleKeyDown(event: Event) {
    const key = event as KeyboardEvent;
    if (key.repeat || !scopedVoiceBindingMatches(config.binding, key)) return;
    hold("window");
  }

  function handleKeyUp(event: Event) {
    if ((event as KeyboardEvent).code === config.binding.code) release("window");
  }

  function handleBlur() {
    release("window");
    release("screen");
  }

  function listen(on: boolean) {
    if (on === listening) return;
    listening = on;
    const target = dependencies.keyTarget;
    if (on) {
      target.addEventListener("keydown", handleKeyDown);
      target.addEventListener("keyup", handleKeyUp);
      target.addEventListener("blur", handleBlur);
    } else {
      target.removeEventListener("keydown", handleKeyDown);
      target.removeEventListener("keyup", handleKeyUp);
      target.removeEventListener("blur", handleBlur);
    }
  }

  function unregisterQuietly(accelerator: string) {
    void dependencies.unregisterGlobal(accelerator).catch(() => {});
  }

  function syncGlobal() {
    const wanted = config.active && config.global ? scopedVoiceAccelerator(config.binding) : null;
    if (wanted === globalAccelerator) return;
    const previous = globalAccelerator;
    const previousRegistered = globalRegistered;
    globalGeneration += 1;
    const generation = globalGeneration;
    globalAccelerator = wanted;
    globalRegistered = false;
    release("global");
    if (previous !== null && previousRegistered) unregisterQuietly(previous);
    if (wanted === null) {
      dependencies.onGlobalStatus("inactive");
      return;
    }
    dependencies
      .registerGlobal(wanted, (state) => {
        if (generation !== globalGeneration) return;
        if (state === "pressed") hold("global");
        else release("global");
      })
      .then(
        () => {
          if (generation !== globalGeneration) {
            // A newer registration of the same key already replaced this
            // one (`registerGlobal` releases the key before it registers);
            // releasing it here would drop the newer one.
            if (globalAccelerator !== wanted) unregisterQuietly(wanted);
            return;
          }
          globalRegistered = true;
          dependencies.onGlobalStatus("registered");
        },
        () => {
          if (generation !== globalGeneration) return;
          dependencies.onGlobalStatus("failed");
        },
      );
  }

  function configure(next: ScopedVoicePushToTalkConfig) {
    const bindingChanged = !sameScopedVoiceBinding(config.binding, next.binding);
    config = next;
    if (!next.active || bindingChanged) releaseAll();
    listen(next.active);
    syncGlobal();
  }

  function dispose() {
    configure({ ...config, active: false });
  }

  function screen(next: boolean) {
    if (next) hold("screen");
    else release("screen");
  }

  return { configure, screen, dispose };
}
