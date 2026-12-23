// People's profile photos, for every place a person shows (test round 1, T9). Two parts:
//
//   - the marks: what this device knows of each account's photo without reading it -- whether it
//     has one, its hash, and at which profile revision. They come from what the app already holds: the
//     account snapshot (the local account, its contacts, and the preview a pending request
//     carried) and the Space member lists
//     (`ScopedSpaceMember.hasAvatar`/`profileRevision`), so a list of hundreds of members costs no
//     read per row. The newest revision seen wins, as `HubApp::profile_avatar` picks its source
//     (`replacesPhotoMark` settles an equal revision).
//   - the loader: one shared, cached read per account, keyed by the mark's photo hash
//     (`shared/ui/photo/imageLoader.ts`): `profile_avatar` for the local account and its friends,
//     `scoped_member_photo` in the mark's Space for a member (P-PRESENCE-SCALE section 3).
//
// `HubAvatar` asks `usePersonPhoto` with its seed (the account id), so every avatar of a person --
// message rows, member lists, voice tiles, People, the identity strip -- shows the same photo
// with initials as the fallback, and none of them reads it twice.

import { useSyncExternalStore } from "react";
import { createStore } from "zustand/vanilla";

import { readProfileAvatar, type AppSnapshot } from "../../bridge/backend";
import { scopedMemberPhoto, type ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { memoryScaledBudget } from "../../shared/browser/deviceMemory";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { createImageLoader, DEFAULT_IMAGE_LOADER_OPTIONS, type ImageLoader } from "../../shared/ui/photo/imageLoader";
import { useImageUrl } from "../../shared/ui/photo/useImage";
import { canonicalStore, type LoadState } from "../canonical/canonicalStore";

/** What is known of one account's photo: whether it has one at `revision`, which, and where to read it. */
export interface PhotoMark {
  hasAvatar: boolean;
  revision: number;
  /**
   * The photo's hash (R4-C-02): the photo itself, since concurrent edits can share a revision.
   * `null` without a photo, and for a request's preview, which has no card.
   */
  photoHash: string | null;
  /** The Space whose member card named it; `null` for the local account and its friends. */
  spaceId: string | null;
}

interface PhotoMarksState {
  marks: ReadonlyMap<string, PhotoMark>;
}

/** F7: one mutable map, never copied whole; each account's views hear only its own change. */
const marks = new Map<string, PhotoMark>();
const markListeners = new Map<string, Set<() => void>>();

export const photoMarks = createStore<PhotoMarksState>(() => ({ marks }));

/** F7: one account's mark changes, without waking every other avatar. */
export function subscribePhotoMark(accountId: string, listener: () => void): () => void {
  let listeners = markListeners.get(accountId);
  if (listeners === undefined) {
    listeners = new Set();
    markListeners.set(accountId, listeners);
  }
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) markListeners.delete(accountId);
  };
}

function notifyMarks(accountIds: Iterable<string>): void {
  for (const accountId of accountIds) {
    for (const listener of markListeners.get(accountId) ?? []) listener();
  }
}

/**
 * Whether `mark` replaces the `known` one. A newer revision always does. Concurrent edits can share
 * a revision (the backend picks the winner by operation id), so at an equal revision another photo
 * or none (`hasAvatar`, `photoHash`) replaces it when it comes from the same source, whose latest
 * word is its current winner, or from the account snapshot (`spaceId` null, the reducer's pick).
 * Another Space's card at that revision never does, so two sources that disagree for a while
 * cannot flip the photo back and forth.
 */
export function replacesPhotoMark(known: PhotoMark | undefined, mark: PhotoMark): boolean {
  if (known === undefined || mark.revision > known.revision) return true;
  if (mark.revision < known.revision) return false;
  if (mark.hasAvatar === known.hasAvatar && mark.photoHash === known.photoHash) return false;
  return mark.spaceId === null || mark.spaceId === known.spaceId;
}

/** The loader version of a mark: the photo's hash, the revision for a preview, `null` without one. */
export function photoMarkVersion(mark: PhotoMark | undefined): string | null {
  if (mark === undefined || !mark.hasAvatar) return null;
  return mark.photoHash ?? `revision:${mark.revision}`;
}

/**
 * Merges `entries` into the marks (`replacesPhotoMark`); only the accounts whose mark changed hear
 * it, so a member list of hundreds never re-renders every avatar.
 */
export function publishPhotoMarks(entries: Iterable<readonly [string, PhotoMark]>): void {
  const changed: string[] = [];
  for (const [accountId, mark] of entries) {
    if (!replacesPhotoMark(marks.get(accountId), mark)) continue;
    marks.set(accountId, mark);
    changed.push(accountId);
  }
  if (changed.length === 0) return;
  photoMarks.setState({ marks });
  notifyMarks(changed);
}

/** F7: drops every mark a Space's member card named, once its member entry is evicted. */
export function dropSpacePhotoMarks(spaceId: string): void {
  const dropped: string[] = [];
  for (const [accountId, mark] of marks) {
    if (mark.spaceId !== spaceId) continue;
    marks.delete(accountId);
    dropped.push(accountId);
  }
  if (dropped.length === 0) return;
  photoMarks.setState({ marks });
  notifyMarks(dropped);
}

/**
 * A pending request's mark: the preview its request carried (decision 2026-10-13), a thumbnail the
 * backend holds with no revision of its own. It ranks below every card, so the friend's own photo
 * replaces it once the request is accepted.
 */
const REQUEST_PREVIEW_REVISION = 0;

/**
 * The marks the account snapshot holds: the local account's, every accepted contact's, and a
 * pending request's preview.
 */
export function marksOfSnapshot(snapshot: AppSnapshot): [string, PhotoMark][] {
  const account = snapshot.account;
  if (account.state !== "ready") return [];
  const marks: [string, PhotoMark][] = [];
  // Read defensively: this runs on every snapshot the store accepts, and a photo mark must never be
  // what breaks a snapshot (a test's partial one, say).
  const own = account.profile;
  if (own != null) {
    const photoHash = own.photoHash ?? null;
    marks.push([account.accountId, { hasAvatar: own.hasAvatar, revision: own.revision, photoHash, spaceId: null }]);
  }
  for (const contact of account.contacts ?? []) {
    const peer = contact.profile;
    if (peer == null) continue;
    if (peer.revision == null) {
      // A pending request has no card: only the preview its request carried shows.
      if (contact.state === "pending" && peer.hasAvatar) {
        const preview = { hasAvatar: true, revision: REQUEST_PREVIEW_REVISION, photoHash: null, spaceId: null };
        marks.push([contact.accountId, preview]);
      }
      continue;
    }
    const photoHash = peer.photoHash ?? null;
    marks.push([contact.accountId, { hasAvatar: peer.hasAvatar, revision: peer.revision, photoHash, spaceId: null }]);
  }
  return marks;
}

/** The marks a Space's member list holds: a member whose card this device holds. */
export function marksOfMembers(
  spaceId: string,
  members: readonly ScopedSpaceMember[],
): [string, PhotoMark][] {
  const marks: [string, PhotoMark][] = [];
  for (const member of members) {
    if (member.profileRevision === null) continue;
    marks.push([
      member.accountId,
      { hasAvatar: member.hasAvatar, revision: member.profileRevision, photoHash: member.photoHash, spaceId },
    ]);
  }
  return marks;
}

export const PERSON_PHOTO_CACHE_MAX_ENTRIES = 512;
export const PERSON_PHOTO_CACHE_MAX_BYTES = 24 * 1024 * 1024;

export const personPhotoLoader: ImageLoader<string> = createImageLoader<string>({
  async load(accountId) {
    const spaceId = marks.get(accountId)?.spaceId ?? null;
    const photo =
      spaceId === null ? await readProfileAvatar(accountId) : await scopedMemberPhoto(spaceId, accountId);
    return photo === null ? null : { bytes: photo.bytes, mediaType: photo.mediaType };
  },
  createObjectUrl: (blob) => URL.createObjectURL(blob),
  revokeObjectUrl: (url) => URL.revokeObjectURL(url),
}, {
  ...DEFAULT_IMAGE_LOADER_OPTIONS,
  maxEntries: PERSON_PHOTO_CACHE_MAX_ENTRIES,
  maxBytes: memoryScaledBudget(isMobileRuntime()
    ? PERSON_PHOTO_CACHE_MAX_BYTES / 3
    : PERSON_PHOTO_CACHE_MAX_BYTES),
});

/** Forgets every mark and photo: the account changed, and another account's people are not these. */
export function resetPersonPhotos(): void {
  marks.clear();
  photoMarks.setState({ marks });
  for (const accountId of markListeners.keys()) notifyMarks([accountId]);
  personPhotoLoader.clear();
}

let fedAccountId: string | null = null;

/** Feeds the marks from a canonical load state; resets them first when the account is another. */
export function feedPhotoMarks(state: LoadState): void {
  if (state.kind !== "ready" || state.snapshot.account.state !== "ready") return;
  if (fedAccountId !== state.snapshot.account.accountId) {
    if (fedAccountId !== null) resetPersonPhotos();
    fedAccountId = state.snapshot.account.accountId;
  }
  publishPhotoMarks(marksOfSnapshot(state.snapshot));
}

canonicalStore.subscribe((state) => feedPhotoMarks(state.loadState));
feedPhotoMarks(canonicalStore.getState().loadState);

/**
 * The `blob:` URL of `accountId`'s profile photo, or null while there is none to show: the
 * account has no photo, it is not held here, or it is still loading (a newer photo loads behind
 * the older photo). Shared by every view of the account.
 */
export function usePersonPhoto(accountId: string | undefined): string | null {
  const id = accountId !== undefined && accountId.length === 64 ? accountId : null;
  // F7: a per-account subscription, so an avatar renders only when its own photo changes.
  const readVersion = () => (id === null ? null : photoMarkVersion(marks.get(id)));
  const version = useSyncExternalStore(
    (listener) => (id === null ? () => undefined : subscribePhotoMark(id, listener)),
    readVersion,
    readVersion,
  );
  return useImageUrl(personPhotoLoader, id, version, id ?? "");
}
