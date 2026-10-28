// A person's avatar art (design-system 11.7): a `blob:` URL of the active
// pack's `renderAvatar`, seeded by the account id and cached (`artCache`).
// Null while the pack's art kit loads or when the pack has no avatar art
// (the default kit), so the avatar shows its own initials meanwhile. The
// URL is created on first render from the cache, so a list never re-renders
// to swap its avatars in.

import { useEffect } from "react";
import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../theme/applyAppearance";
import { loadPackKits, packKitsStore } from "../../theme/packRegistry";
import { DEFAULT_ART_KIT } from "../../theme/themePack";
import { userTextLocale } from "../../theme/userTextLang";
import { AVATAR_CACHE_LIMIT, PICTURE_CACHE_LIMIT, avatarKey, createUrlCache, otherExperience } from "./artCache";
import { revokeUrl, svgUrl } from "./artRaster";
import { idInitials, initials } from "./initials";
import { expandedArtChoices } from "./expandedArtChoices";

export const avatarUrls = createUrlCache(AVATAR_CACHE_LIMIT, revokeUrl);
export const pictureUrls = createUrlCache(PICTURE_CACHE_LIMIT, revokeUrl);

// An experience change revokes the other experiences' art.
appliedAppearanceStore.subscribe((state, previous) => {
  if (state.effective.experience === previous.effective.experience) return;
  const stale = otherExperience(state.effective.look);
  avatarUrls.drop(stale);
  pictureUrls.drop(stale);
});

export interface AvatarArtInput {
  /** The account id. */
  seed: string;
  name: string;
  /** The avatar's CSS size. */
  size: number;
}

/** Loads the active pack's kits once they are needed (idle priority is the pack registry's). */
export function useActiveArtKit() {
  const experience = useStore(appliedAppearanceStore, (state) => state.effective.experience);
  const kit = useStore(packKitsStore, (state) => state.art[experience]);
  useEffect(() => {
    if (kit === undefined) void loadPackKits(experience).catch(() => undefined);
  }, [experience, kit]);
  return kit === undefined || kit === DEFAULT_ART_KIT ? null : kit;
}

export function useAvatarArt({ seed, name, size }: AvatarArtInput): string | null {
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const kit = useActiveArtKit();
  const account = useStore(expandedArtChoices, (state) => state.accountId);
  const scene = useStore(expandedArtChoices, (state) => state.lens?.[seed]);
  useEffect(() => {
    if (look.startsWith("lens-") && seed !== ""
      && expandedArtChoices.getState().accountId === account) {
      expandedArtChoices.getState().reconcile("lens", [seed], true);
    }
  }, [account, look, seed]);
  if (kit === null || seed === "") return null;
  // Initials follow the name's own language, like Space codes, so the cached
  // picture never depends on the UI locale; a name without words falls back
  // to the account id (design-system 11.3).
  const drawn = initials(name, userTextLocale(name)) || idInitials(seed);
  const cacheSeed = look.startsWith("lens-") && scene !== undefined ? `${seed}:scene-${scene}` : seed;
  return avatarUrls.get(avatarKey(look, cacheSeed, drawn, dpr), () =>
    svgUrl(kit.renderAvatar(seed, drawn, look, Math.round(size * dpr))),
  );
}
