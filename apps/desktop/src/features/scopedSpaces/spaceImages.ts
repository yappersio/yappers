// A Space's icon, for every place the Space shows (test round 1, T9): the shared image loader
// (`shared/ui/photo/imageLoader.ts`) keyed by the Space, versioned by its avatar operation id, so
// the switcher, the header, the settings and Home each read and decrypt it once between them.
//
// A Space's icon is members-only, and the ciphertext may not be on this device yet. The loader
// fetches it from a peer first when the Space list says it is not held (`available: false`),
// then reads the decrypted image. Either step can fail while no peer is reachable; the loader
// retries after growing delays for as long as something shows the icon, and again whenever
// something new starts showing it, so an icon that is missing today arrives once a peer is back
// without the reader doing anything. A new icon (a new operation id) loads behind the old one.

import { useSyncExternalStore } from "react";
import { useShallow } from "zustand/react/shallow";

import { scopedFetchSpaceAvatar, scopedSpaceAvatarImage } from "../../bridge/scopedAvatarBridge";
import type { ScopedSpaceAvatarSummary } from "../../bridge/scopedSpacesBridge";
import { memoryScaledBudget } from "../../shared/browser/deviceMemory";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import {
  createImageLoader,
  DEFAULT_IMAGE_LOADER_OPTIONS,
  type ImageLoader,
  type ImageLoaderOptions,
  type ImageSnapshot,
} from "../../shared/ui/photo/imageLoader";
import { useImage } from "../../shared/ui/photo/useImage";

import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, type ScopedSpaceQueryState } from "./scopedSpaceQueryStore";

/** What loading a Space's icon needs: the Space, and whether its ciphertext is already held. */
export interface SpaceImageArgs {
  spaceId: string;
  available: boolean;
}

export interface SpaceImageDeps {
  fetchAvatar: typeof scopedFetchSpaceAvatar;
  avatarImage: typeof scopedSpaceAvatarImage;
  createObjectUrl(blob: Blob): string;
  revokeObjectUrl(url: string): void;
}

function decodeBase64(base64: string): Uint8Array<ArrayBuffer> {
  const binary = atob(base64);
  const bytes = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index += 1) bytes[index] = binary.charCodeAt(index);
  return bytes;
}

export function createSpaceImageLoader(deps: SpaceImageDeps, options?: ImageLoaderOptions): ImageLoader<SpaceImageArgs> {
  return createImageLoader<SpaceImageArgs>(
    {
      async load({ spaceId, available }) {
        if (!available) await deps.fetchAvatar(spaceId);
        const { image } = await deps.avatarImage(spaceId);
        return image === null ? null : { bytes: decodeBase64(image.dataBase64), mediaType: image.mediaType };
      },
      createObjectUrl: deps.createObjectUrl,
      revokeObjectUrl: deps.revokeObjectUrl,
    },
    options,
  );
}

export const SPACE_IMAGE_CACHE_MAX_ENTRIES = 256;
export const SPACE_IMAGE_CACHE_MAX_BYTES = 8 * 1024 * 1024;

export const spaceImageLoader = createSpaceImageLoader({
  fetchAvatar: scopedFetchSpaceAvatar,
  avatarImage: scopedSpaceAvatarImage,
  createObjectUrl: (blob) => URL.createObjectURL(blob),
  revokeObjectUrl: (url) => URL.revokeObjectURL(url),
}, {
  ...DEFAULT_IMAGE_LOADER_OPTIONS,
  maxEntries: SPACE_IMAGE_CACHE_MAX_ENTRIES,
  maxBytes: memoryScaledBudget(isMobileRuntime() ? SPACE_IMAGE_CACHE_MAX_BYTES / 2 : SPACE_IMAGE_CACHE_MAX_BYTES),
});

/** The loader's view of `spaceId`'s icon given its summary (`null`: the Space has none). */
export function useSpaceImage(spaceId: string, avatar: ScopedSpaceAvatarSummary | null): ImageSnapshot {
  return useImage(spaceImageLoader, avatar === null ? null : spaceId, avatar?.operationId ?? null, {
    spaceId,
    available: avatar?.available ?? true,
  });
}

/** The icon summary the Space list holds for `spaceId`; `null` while the Space is unknown or has none. */
function avatarSummaryOf(state: ScopedSpaceQueryState, spaceId: string): ScopedSpaceAvatarSummary | null {
  const list = state.entries[SCOPED_SPACE_LIST_KEY];
  if (list?.kind !== "spaceList") return null;
  return list.spaces.find((space) => space.spaceId === spaceId)?.avatar ?? null;
}

/** The Space's icon summary as the list holds it, kept current: what a view of the Space needs to show its icon. */
export function useSpaceAvatarSummary(spaceId: string): ScopedSpaceAvatarSummary | null {
  // Read current state for SSR too; the initial snapshot may predate the Space list.
  const select = useShallow((state: ScopedSpaceQueryState) => avatarSummaryOf(state, spaceId));
  const read = () => select(scopedSpaceQueryStore.getState());
  return useSyncExternalStore(scopedSpaceQueryStore.subscribe, read, read);
}

/**
 * The `blob:` URL of `spaceId`'s uploaded icon, or `null` while the Space has none or it is still
 * being fetched: for a tile that draws its own art and shows the icon in its place once it is there.
 */
export function useSpaceIconUrl(spaceId: string): string | null {
  const avatar = useSpaceAvatarSummary(spaceId);
  return useSpaceImage(spaceId, avatar).url;
}

/** The operation id of the Space's current icon as the list holds it now (for a check made after an await); `null` for none. */
export function currentAvatarOperationId(spaceId: string): string | null {
  return avatarSummaryOf(scopedSpaceQueryStore.getState(), spaceId)?.operationId ?? null;
}
