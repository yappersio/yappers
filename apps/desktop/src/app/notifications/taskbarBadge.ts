// The unread count on the app's icon (plan slice T5). Windows shows it as an overlay icon on the
// taskbar button (`Window.setOverlayIcon`, an image drawn with the count); macOS and Linux as the
// dock or launcher badge (`Window.setBadgeCount`, which Windows does not support). A count of zero
// clears it. Updates come in bursts (a message refreshes several lists), so they wait a moment and
// only the last one is written; writes never overtake each other. Every native call is best
// effort: the preview, the tests and a desktop without a launcher API have no such window, and a
// refused call never becomes an app error.

import type { Image } from "@tauri-apps/api/image";

/** The subset of the Tauri window the badge uses; tests pass a fake. */
export interface BadgeTarget {
  setBadgeCount(count?: number): Promise<void>;
  setOverlayIcon(icon?: Image): Promise<void>;
}

export interface TaskbarBadgeDeps {
  /** The platform shows the count as a taskbar overlay icon (Windows) rather than a dock badge. */
  overlay: boolean;
  /** The native window, or `null` without one. */
  target(): BadgeTarget | null;
  /** The overlay icon drawn with `count` (at least 1), or `null` when it cannot be drawn. */
  icon(count: number): Promise<Image | null>;
  /** Runs `run` after `ms` milliseconds; returns the cancellation. */
  schedule(run: () => void, ms: number): () => void;
}

export interface TaskbarBadge {
  /** Shows `count`; 0 clears the badge. */
  update(count: number): void;
  /**
   * Writes the count on show again. Hiding the window to the tray removes its taskbar button and
   * the overlay with it, so a window shown again writes what it last showed.
   */
  refresh(): void;
  /** Clears the badge now and forgets anything pending. */
  clear(): void;
}

/** How long an update waits for a newer one before it is written. */
export const BADGE_DEBOUNCE_MS = 150;

export function createTaskbarBadge(deps: TaskbarBadgeDeps): TaskbarBadge {
  let wanted = 0;
  let written = 0;
  let cancel: (() => void) | null = null;
  let writes: Promise<void> = Promise.resolve();

  async function write(count: number): Promise<void> {
    const target = deps.target();
    if (target === null) return;
    if (!deps.overlay) {
      await target.setBadgeCount(count === 0 ? undefined : count);
      return;
    }
    if (count === 0) {
      await target.setOverlayIcon(undefined);
      return;
    }
    const icon = await deps.icon(count);
    if (icon !== null) await target.setOverlayIcon(icon);
  }

  function flush() {
    cancel = null;
    if (wanted === written) return;
    const count = wanted;
    written = count;
    writes = writes.then(() => write(count)).catch(() => undefined);
  }

  return {
    update(count) {
      const next = Number.isFinite(count) ? Math.max(0, Math.floor(count)) : 0;
      if (next === wanted) return;
      wanted = next;
      cancel?.();
      cancel = deps.schedule(flush, BADGE_DEBOUNCE_MS);
    },
    refresh() {
      if (written === 0) return;
      const count = written;
      writes = writes.then(() => write(count)).catch(() => undefined);
    },
    clear() {
      cancel?.();
      cancel = null;
      wanted = 0;
      flush();
    },
  };
}

/** The overlay icon's label: the count, and "99+" past two digits. */
export function badgeLabel(count: number): string {
  return count > 99 ? "99+" : String(count);
}

/** Whether the user agent is Windows, where the count is an overlay icon. */
export function usesOverlayIcon(userAgent: string): boolean {
  return /windows/i.test(userAgent);
}
