/** Types for `app-lock-backend.mjs`, the preview's app password and lock (test round 1, T30). */

/** The password of a preview device that starts with one. */
export const PREVIEW_APP_PASSWORD: string;

/** Where the URL says a device starts (`?lock=set|locked|sealed`, `&failures=N`). */
export interface AppLockParams {
  mode: "none" | "set" | "locked" | "sealed";
  failures: number;
}

export function readLockParams(search: string): AppLockParams;

export interface AppLockBackendOptions {
  /** Sends a Tauri event to the page. */
  emit(event: string, payload: unknown): void;
  params?: AppLockParams;
  /** Waits `ms` (the key derivation); the tests pass an instant one. */
  pause?(ms: number): Promise<void>;
  now?(): number;
}

export interface AppLockBackend {
  handles(command: string): boolean;
  invoke(command: string, args?: Record<string, unknown>): Promise<unknown>;
  /** What a second window or a script does to this device. */
  outside: {
    lock(): unknown;
    unlock(): unknown;
    removePassword(): unknown;
  };
}

export function createAppLockBackend(options: AppLockBackendOptions): AppLockBackend;
