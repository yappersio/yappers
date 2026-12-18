// A Space's banner and a channel's cover, for every place they show: the shared image loader
// (`shared/ui/photo/imageLoader.ts`) keyed by the Space (or the Space and channel), versioned by
// the operation id of the record that set it, exactly as `spaceImages.ts` does for the icon. The
// ciphertext may not be on this device yet: the loader fetches it from a peer first when the
// summary says it is not held, retries after growing delays while something shows it, and a new
// cover (a new operation id) loads behind the old one. Only a view of the Space or channel
// retains an entry, so nothing is fetched for a Space or channel nobody has open.

import { useSyncExternalStore } from "react";
import { useShallow } from "zustand/react/shallow";

import {
  scopedChannelCoverImage,
  scopedFetchChannelCover,
  scopedFetchSpaceBanner,
  scopedSpaceBannerImage,
  type ScopedCoverSummary,
} from "../../bridge/scopedCoverBridge";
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

/** What loading a cover needs: where it lives, and whether its ciphertext is already held. */
export interface CoverImageArgs {
  spaceId: string;
  /** The channel whose cover it is; `null` for a Space's banner. */
  channelId: string | null;
  available: boolean;
}

export interface CoverImageDeps {
  fetchBanner: typeof scopedFetchSpaceBanner;
  bannerImage: typeof scopedSpaceBannerImage;
  fetchCover: typeof scopedFetchChannelCover;
  coverImage: typeof scopedChannelCoverImage;
  createObjectUrl(blob: Blob): string;
  revokeObjectUrl(url: string): void;
}

function decodeBase64(base64: string): Uint8Array<ArrayBuffer> {
  const binary = atob(base64);
  const bytes = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index += 1) bytes[index] = binary.charCodeAt(index);
  return bytes;
}

export function createCoverImageLoader(
  deps: CoverImageDeps,
  options?: ImageLoaderOptions,
): ImageLoader<CoverImageArgs> {
  return createImageLoader<CoverImageArgs>(
    {
      async load({ spaceId, channelId, available }) {
        if (channelId === null) {
          if (!available) await deps.fetchBanner(spaceId);
          const { image } = await deps.bannerImage(spaceId);
          return image === null ? null : { bytes: decodeBase64(image.dataBase64), mediaType: image.mediaType };
        }
        if (!available) await deps.fetchCover(spaceId, channelId);
        const { image } = await deps.coverImage(spaceId, channelId);
        return image === null ? null : { bytes: decodeBase64(image.dataBase64), mediaType: image.mediaType };
      },
      createObjectUrl: deps.createObjectUrl,
      revokeObjectUrl: deps.revokeObjectUrl,
    },
    options,
  );
}

export const COVER_IMAGE_CACHE_MAX_ENTRIES = 64;
export const COVER_IMAGE_CACHE_MAX_BYTES = 16 * 1024 * 1024;

export const coverImageLoader = createCoverImageLoader({
  fetchBanner: scopedFetchSpaceBanner,
  bannerImage: scopedSpaceBannerImage,
  fetchCover: scopedFetchChannelCover,
  coverImage: scopedChannelCoverImage,
  createObjectUrl: (blob) => URL.createObjectURL(blob),
  revokeObjectUrl: (url) => URL.revokeObjectURL(url),
}, {
  ...DEFAULT_IMAGE_LOADER_OPTIONS,
  maxEntries: COVER_IMAGE_CACHE_MAX_ENTRIES,
  maxBytes: memoryScaledBudget(isMobileRuntime() ? COVER_IMAGE_CACHE_MAX_BYTES / 2 : COVER_IMAGE_CACHE_MAX_BYTES),
});

/** The loader entry of a Space banner (`channelId` null) or a channel cover. */
export function coverKey(spaceId: string, channelId: string | null): string {
  return channelId === null ? `banner:${spaceId}` : `cover:${spaceId}:${channelId}`;
}

/** The loader's view of a Space's banner or a channel's cover given its summary (`null`: none is set). */
export function useCoverImage(spaceId: string, channelId: string | null, cover: ScopedCoverSummary | null): ImageSnapshot {
  return useImage(coverImageLoader, cover === null ? null : coverKey(spaceId, channelId), cover?.operationId ?? null, {
    spaceId,
    channelId,
    available: cover?.available ?? true,
  });
}

/** The banner summary the Space list holds for `spaceId`; `null` while the Space is unknown or has none. */
function bannerSummaryOf(state: ScopedSpaceQueryState, spaceId: string): ScopedCoverSummary | null {
  const list = state.entries[SCOPED_SPACE_LIST_KEY];
  if (list?.kind !== "spaceList") return null;
  return list.spaces.find((space) => space.spaceId === spaceId)?.banner ?? null;
}

/** The Space's banner summary as the list holds it, kept current. */
export function useSpaceBannerSummary(spaceId: string): ScopedCoverSummary | null {
  const select = useShallow((state: ScopedSpaceQueryState) => bannerSummaryOf(state, spaceId));
  const read = () => select(scopedSpaceQueryStore.getState());
  return useSyncExternalStore(scopedSpaceQueryStore.subscribe, read, read);
}

/** What a view of a Space's banner needs: its `blob:` URL once decoded bytes are there, and where to keep in view. */
export interface SpaceBanner {
  /** `null` while the Space has no banner or it is still being fetched. */
  url: string | null;
  /** The summary's operation id (`null` for none): a view keys its decode state by it. */
  operationId: string | null;
  /** The CSS `object-position` of its focal point, `"50% 50%"` for none. */
  objectPosition: string;
}

export function coverObjectPosition(cover: ScopedCoverSummary | null): string {
  return cover === null ? "50% 50%" : `${cover.focalX}% ${cover.focalY}%`;
}

/** The banner of `spaceId` (public: the onboarding preview and the Space header read it too). */
export function useSpaceBanner(spaceId: string): SpaceBanner {
  const banner = useSpaceBannerSummary(spaceId);
  const image = useCoverImage(spaceId, null, banner);
  return {
    url: banner === null ? null : image.url,
    operationId: banner?.operationId ?? null,
    objectPosition: coverObjectPosition(banner),
  };
}

/** The `blob:` URL of `spaceId`'s banner, or `null` while the Space has none or it is still being fetched. */
export function useSpaceBannerUrl(spaceId: string): string | null {
  return useSpaceBanner(spaceId).url;
}
