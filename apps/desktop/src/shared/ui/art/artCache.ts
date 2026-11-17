// The small-art caches (design-system 11.7, 11.11): generated SVGs as
// `blob:` URLs in least-recently-used maps, revoked on eviction and on an
// experience change. Vector art is keyed by look and seed only (one SVG
// serves every size); Pixel City's sprites add the integer device scale,
// since they are drawn per scale. Keys are the only place here that branch
// on the experience (design-system 2.9). Scrolling a 500-member list or the
// timeline therefore never regenerates an avatar.

import { LOOKS, type LookId } from "../../theme/experiences";
import { getThemePack } from "../../theme/packRegistry";

/** Avatars kept (design-system 11.7). */
export const AVATAR_CACHE_LIMIT = 2_048;
/** Thumbnails, portholes and empty-state art kept. */
export const PICTURE_CACHE_LIMIT = 512;

export interface UrlCache {
  /** The cached URL of `key`, created by `create` on a miss; marks it recently used. */
  get(key: string, create: () => string): string;
  peek(key: string): string | null;
  /** Revokes and drops every entry whose key `matches`. */
  drop(matches: (key: string) => boolean): void;
  size(): number;
}

export function createUrlCache(limit: number, revoke: (url: string) => void): UrlCache {
  // Map order is recency order: the first entry is the least recently used.
  const entries = new Map<string, string>();
  return {
    get(key, create) {
      const cached = entries.get(key);
      if (cached !== undefined) {
        entries.delete(key);
        entries.set(key, cached);
        return cached;
      }
      const url = create();
      entries.set(key, url);
      while (entries.size > limit) {
        const [oldest, oldUrl] = entries.entries().next().value as [string, string];
        entries.delete(oldest);
        revoke(oldUrl);
      }
      return url;
    },
    peek: (key) => entries.get(key) ?? null,
    drop(matches) {
      for (const [key, url] of entries) {
        if (!matches(key)) continue;
        entries.delete(key);
        revoke(url);
      }
    },
    size: () => entries.size,
  };
}

/** Pixel City draws its sprites per integer device scale (design-system 4.5, 6.27). */
export function integerScale(dpr: number): number {
  return Math.max(1, Math.round(dpr));
}

/**
 * The avatar key: look, seed and the initials drawn (a rename makes a new
 * picture), plus the integer scale for Pixel City.
 */
export function avatarKey(look: LookId, seed: string, initials: string, dpr: number): string {
  const key = `${look}|${seed}|${initials}`;
  return getThemePack(LOOKS[look].experience).integerScaleArt === true ? `${key}|x${integerScale(dpr)}` : key;
}

/** The key of a place picture (`thumb`, `porthole`) or an empty-state picture. */
export function pictureKey(look: LookId, kind: string, id: string, px: number): string {
  return `${look}|${kind}|${id}|${px}`;
}

/** True for keys of another experience than `look`'s (what an experience change revokes). */
export function otherExperience(look: LookId): (key: string) => boolean {
  const experience = LOOKS[look].experience;
  return (key) => {
    const keyLook = key.slice(0, key.indexOf("|")) as LookId;
    return LOOKS[keyLook]?.experience !== experience;
  };
}
