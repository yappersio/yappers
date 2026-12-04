// The answers that Space invitation cards show (test round 1, T7), kept briefly. A card asks for
// its preview only when the reader presses Load preview, Join or Try again; a timeline mounts the
// row again each time it scrolls back, so the same answer is kept for a few seconds and one lookup
// is shared by the cards that ask for the same link at once. The backend keeps its own answer for
// 30 seconds and reads "joined" and "expired" from local state on every call, so a fresh look
// (`fresh`, what Join and Try again ask for) is cheap and always tells the state now. A
// nobody-answered ("unreachable") answer is kept for less time than the rest, and a lookup that
// failed outright is never kept.

import { scopedPreviewJoin, type ScopedJoinPreview } from "../../bridge/linkPreviewBridge";

/** How long an answer counts. */
const KEPT_MS = 20_000;
/** How long an "unreachable" answer counts. */
const UNREACHABLE_KEPT_MS = 4_000;
/** Answers kept, least recently used out first. */
const KEPT_ANSWERS = 64;

export interface InvitePreviewCache {
  /**
   * The state of `link`; `fresh` skips the kept answer. `userAsked` is true only for a preview
   * the reader asked for ("Load preview" on a `needsClick` card), so the backend may dial it.
   * `fromFriend` names the friend who sent the link (`scopedPreviewJoin`). A failed lookup is
   * thrown.
   */
  load(link: string, fresh?: boolean, userAsked?: boolean, fromFriend?: string | null): Promise<ScopedJoinPreview>;
  /** The answer kept for `link`, if it still counts. */
  peek(link: string): ScopedJoinPreview | null;
}

export interface InvitePreviewCacheDependencies {
  preview(link: string, userAsked?: boolean, fromFriend?: string | null): Promise<ScopedJoinPreview>;
  now(): number;
  /** False forever once this cache's owning session has ended. */
  current?(): boolean;
}

export function createInvitePreviewCache(
  dependencies: InvitePreviewCacheDependencies = { preview: scopedPreviewJoin, now: Date.now },
): InvitePreviewCache {
  const kept = new Map<string, { preview: ScopedJoinPreview; at: number }>();
  const running = new Map<string, Promise<ScopedJoinPreview>>();

  function counts(entry: { preview: ScopedJoinPreview; at: number }): boolean {
    const lifetime = entry.preview.status === "unreachable" ? UNREACHABLE_KEPT_MS : KEPT_MS;
    return dependencies.now() - entry.at < lifetime;
  }

  function peek(link: string): ScopedJoinPreview | null {
    if (dependencies.current?.() === false) return null;
    const entry = kept.get(link);
    if (entry === undefined) return null;
    if (!counts(entry)) {
      kept.delete(link);
      return null;
    }
    kept.delete(link);
    kept.set(link, entry);
    return entry.preview;
  }

  return {
    peek,
    load(link, fresh = false, userAsked = false, fromFriend = null) {
      if (dependencies.current?.() === false) return Promise.reject(new Error("Preview session ended"));
      if (!fresh) {
        const held = peek(link);
        if (held !== null) return Promise.resolve(held);
        const shared = running.get(link);
        if (shared !== undefined) return shared;
      }
      const looking = dependencies
        .preview(link, userAsked, fromFriend)
        .then((preview) => {
          if (dependencies.current?.() === false) throw new Error("Preview session ended");
          // A slower earlier request must not replace a later explicit refresh.
          if (running.get(link) !== looking) return preview;
          kept.delete(link);
          kept.set(link, { preview, at: dependencies.now() });
          if (kept.size > KEPT_ANSWERS) kept.delete(kept.keys().next().value!);
          return preview;
        })
        .finally(() => {
          if (running.get(link) === looking) running.delete(link);
        });
      running.set(link, looking);
      return looking;
    },
  };
}
