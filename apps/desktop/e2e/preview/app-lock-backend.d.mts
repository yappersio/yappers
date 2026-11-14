/** Types for `app-lock-backend.mjs`, the preview's app password and lock (test round 1, T30). */

/** The password of a preview device that starts with one. */
export const PREVIEW_APP_PASSWORD: string;

/** How long the mock's key derivation takes, in milliseconds. */
export const KDF_MS: number;

/** Throws a refusal as a command rejects: `{ code }`, with `retryAtMs` when it names a wait. */
export function refuse(code: string, retryAtMs?: number): never;

/** The content-free facts the lock screen may show (#171). */
export interface LockIndicators {
  mirroredSpaces: number;
  heldBackups: number;
  privateMode: boolean;
}

/** Where the URL says a device starts (`?lock=set|locked|sealed`, `&failures=N`, `&mirrors=N`, `&backups=N`, `&private=1`). */
export interface AppLockParams {
  mode: "none" | "set" | "locked" | "sealed";
  failures: number;
  indicators: LockIndicators;
}

export function readLockIndicators(search: string): LockIndicators;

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
  /** Whether a password is set (the deadhand mock's availability). */
  passwordSet(): boolean;
  /** The Unix millisecond before which an entry is refused as backed off; `null` without backoff. */
  throttledUntil(): number | null;
  /**
   * The check a command that needs the current password makes: the app unlocked (unless
   * `requireUnlocked` is false), then the password, which backs the next entry off when wrong.
   */
  check(password: string, options?: { requireUnlocked?: boolean }): void;
  /** What a second window or a script does to this device. */
  outside: {
    lock(): unknown;
    unlock(): unknown;
    removePassword(): unknown;
  };
}

export function createAppLockBackend(options: AppLockBackendOptions): AppLockBackend;
