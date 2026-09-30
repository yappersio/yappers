/** Types for `deadhand-backend.mjs`, the preview's deadhand pack (test round 1, T44). */

import type { AppLockBackend } from "./app-lock-backend.mjs";

/** The recovery phrase of a preview device that holds one. */
export const PREVIEW_RECOVERY_PHRASE: readonly string[];

/** The panic shortcut and the duress password of a preview device that starts with them on. */
export const PREVIEW_PANIC_SHORTCUT: string;
export const PREVIEW_DURESS_PASSWORD: string;

/** Where the URL says a device starts (`?deadhand=panic,duress,inactivity`, `&words=none`...). */
export interface DeadhandParams {
  panic: boolean;
  duress: boolean;
  inactivity: boolean;
  words: boolean;
  otherDevice: boolean;
  shortcutBusy: boolean;
}

export function readDeadhandParams(search: string): DeadhandParams;

export interface DeadhandBackendOptions {
  /** Sends a Tauri event to the page. */
  emit(event: string, payload: unknown): void;
  /** The app lock mock the deadhand sits on. */
  appLock: AppLockBackend;
  params?: DeadhandParams;
  /** What the page does when a wipe happens (hides itself). */
  onWipe?(): void;
  /** Waits `ms` (the key derivation); the tests pass an instant one. */
  pause?(ms: number): Promise<void>;
  now?(): number;
}

export interface DeadhandBackend {
  handles(command: string): boolean;
  invoke(command: string, args?: Record<string, unknown>): Promise<unknown>;
  /** What the page registered with the global-shortcut plugin, as accelerators. */
  registered(): string[];
  /** Plays a press of a registered shortcut; whether one was registered. */
  press(accelerator: string): boolean;
  /** How often the window was asked to come back. */
  summons(): number;
  /** What a second window or a script does to this device. */
  outside: {
    turnOff(): unknown;
  };
  wiped(): boolean;
}

export function createDeadhandBackend(options: DeadhandBackendOptions): DeadhandBackend;
