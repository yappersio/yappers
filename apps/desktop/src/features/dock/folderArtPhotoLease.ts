// A folder's photo as an `<img>` shows it. The photo is stored as a `data:` URL
// (`folderArtStore.ts`), which the app's `img-src` does not allow; each shown
// photo is decoded again, checked as the store checks it, and lent out as a
// `blob:` URL for as long as that stored value is the one shown. A new value,
// or the glyph going away, revokes the URL lent for the old one.

import { decodeFolderArtPhoto } from "./folderArtStore";

export interface ObjectUrls {
  create(blob: Blob): string;
  revoke(url: string): void;
}

const browserObjectUrls: ObjectUrls = {
  create: (blob) => URL.createObjectURL(blob),
  revoke: (url) => URL.revokeObjectURL(url),
};

export interface FolderArtPhotoLease {
  /**
   * The `blob:` URL for the stored `source`, kept while `source` stays the same; `null` for no
   * photo or one that does not decode, so the glyph falls back to the folder.
   */
  show(source: string | null): string | null;
  /** Revokes the URL lent out, if any. */
  release(): void;
}

export function createFolderArtPhotoLease(
  objectUrls: ObjectUrls = browserObjectUrls,
): FolderArtPhotoLease {
  let lent: { source: string; url: string | null } | null = null;

  function release() {
    if (lent?.url != null) objectUrls.revoke(lent.url);
    lent = null;
  }

  return {
    show(source) {
      if (lent !== null && lent.source === source) return lent.url;
      release();
      if (source === null) return null;
      const blob = decodeFolderArtPhoto(source);
      lent = { source, url: blob === null ? null : objectUrls.create(blob) };
      return lent.url;
    },
    release,
  };
}
