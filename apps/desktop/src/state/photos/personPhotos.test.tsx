import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { AppSnapshot, ContactSnapshot, ProfileSnapshot } from "../../bridge/backend";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";

import {
  feedPhotoMarks,
  marksOfMembers,
  marksOfSnapshot,
  personPhotoLoader,
  photoMarks,
  publishPhotoMarks,
  replacesPhotoMark,
  resetPersonPhotos,
  usePersonPhoto,
} from "./personPhotos";

vi.mock("../../bridge/backend", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../bridge/backend")>()),
  readProfileAvatar: vi.fn(),
}));

const { readProfileAvatar } = await import("../../bridge/backend");

const ME = "a".repeat(64);
const ADA = "b".repeat(64);
const BOB = "c".repeat(64);
const CAL = "d".repeat(64);
const PNG = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

function profile(revision: number, hasAvatar: boolean): ProfileSnapshot {
  return { displayName: "Me", about: null, status: null, hasAvatar, banner: null, revision };
}

function contact(
  accountId: string,
  state: ContactSnapshot["state"],
  peer: { hasAvatar: boolean; revision: number | null } | null,
): ContactSnapshot {
  return {
    accountId,
    state,
    requestId: null,
    profile: peer === null ? null : { displayName: "Peer", about: null, status: null, banner: null, ...peer },
    canAccept: false,
    canIgnore: false,
    canBlock: true,
  };
}

function snapshot(
  own: ProfileSnapshot | null,
  contacts: ContactSnapshot[],
  accountId: string = ME,
): AppSnapshot {
  return {
    revision: 1,
    backend: {
      storeOpen: true,
      schemaVersion: 1,
      supportedSchemaVersion: 1,
      contentStorageDegraded: false,
      network: { state: "ready" },
      mailbox: { state: "ready" },
    },
    account: {
      state: "ready",
      accountId,
      deviceId: "d".repeat(64),
      deviceGeneration: 1,
      profile: own,
      friendInvite: null,
      contacts,
      devices: { manifestId: "m", items: [] },
      isAdmin: false,
      backupPending: false,
    },
  };
}

function member(accountId: string, hasAvatar: boolean, profileRevision: number | null): ScopedSpaceMember {
  return {
    accountId,
    isOwner: false,
    isLocal: false,
    displayName: null,
    membershipOperationId: "e".repeat(64),
    isAdmin: false,
    roleIds: [],
    hasAvatar,
    profileRevision,
  };
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.mocked(readProfileAvatar).mockReset();
  resetPersonPhotos();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("the photo marks", () => {
  it("come from the local profile and every accepted contact that has a revision", () => {
    const marks = marksOfSnapshot(
      snapshot(profile(4, true), [
        contact(ADA, "accepted", { hasAvatar: true, revision: 2 }),
        contact(BOB, "accepted", { hasAvatar: false, revision: 5 }),
        // A pending request that carried no preview: no revision, no photo held.
        contact(CAL, "pending", { hasAvatar: false, revision: null }),
      ]),
    );
    expect(marks).toEqual([
      [ME, { hasAvatar: true, revision: 4, spaceId: null }],
      [ADA, { hasAvatar: true, revision: 2, spaceId: null }],
      [BOB, { hasAvatar: false, revision: 5, spaceId: null }],
    ]);
  });

  it("mark a pending request's preview below every card, so the accepted friend's photo replaces it", () => {
    const pending = marksOfSnapshot(
      snapshot(profile(1, false), [
        contact(ADA, "pending", { hasAvatar: true, revision: null }),
        contact(BOB, "pending", { hasAvatar: false, revision: null }),
        contact(CAL, "ignored", { hasAvatar: true, revision: null }),
      ]),
    );
    expect(pending).toEqual([
      [ME, { hasAvatar: false, revision: 1, spaceId: null }],
      [ADA, { hasAvatar: true, revision: 0, spaceId: null }],
    ]);
    publishPhotoMarks(pending);
    const accepted = snapshot(profile(1, false), [contact(ADA, "accepted", { hasAvatar: true, revision: 1 })]);
    publishPhotoMarks(marksOfSnapshot(accepted));
    expect(photoMarks.getState().marks[ADA]).toEqual({ hasAvatar: true, revision: 1, spaceId: null });
  });

  it("skip an account with no profile yet and a snapshot with no ready account", () => {
    expect(marksOfSnapshot(snapshot(null, [contact(ADA, "blocked", null)]))).toEqual([]);
    const notReady: AppSnapshot = {
      ...snapshot(null, []),
      account: { state: "uninitialized", pairing: null },
    };
    expect(marksOfSnapshot(notReady)).toEqual([]);
  });

  it("never break on a snapshot with parts missing: they are read as absent", () => {
    const partial = { account: { state: "ready", accountId: ME } } as unknown as AppSnapshot;
    expect(marksOfSnapshot(partial)).toEqual([]);
    const noPeerProfile = {
      account: { state: "ready", accountId: ME, profile: undefined, contacts: [{ accountId: ADA }] },
    } as unknown as AppSnapshot;
    expect(marksOfSnapshot(noPeerProfile)).toEqual([]);
  });

  it("come from the members whose card is held", () => {
    expect(
      marksOfMembers("space", [member(ADA, true, 3), member(BOB, false, 1), member(CAL, false, null)]),
    ).toEqual([
      [ADA, { hasAvatar: true, revision: 3, spaceId: "space" }],
      [BOB, { hasAvatar: false, revision: 1, spaceId: "space" }],
    ]);
  });

  it("keep the newest revision of an account, whatever source says otherwise later", () => {
    publishPhotoMarks([[ADA, { hasAvatar: true, revision: 3, spaceId: null }]]);
    publishPhotoMarks([[ADA, { hasAvatar: false, revision: 2, spaceId: null }]]);
    expect(photoMarks.getState().marks[ADA]).toEqual({ hasAvatar: true, revision: 3, spaceId: null });
    // A removal is a newer revision.
    publishPhotoMarks([[ADA, { hasAvatar: false, revision: 4, spaceId: null }]]);
    expect(photoMarks.getState().marks[ADA]).toEqual({ hasAvatar: false, revision: 4, spaceId: null });
  });

  it("take an equal-revision winner from the same source or the account snapshot (R4-C-02)", () => {
    // Two devices both authored revision 4; the operation-id winner set the photo.
    publishPhotoMarks([[ME, { hasAvatar: false, revision: 4, spaceId: null }]]);
    publishPhotoMarks([[ME, { hasAvatar: true, revision: 4, spaceId: null }]]);
    expect(photoMarks.getState().marks[ME]).toEqual({ hasAvatar: true, revision: 4, spaceId: null });
    // A Space's own card settles the same way, and the snapshot outranks it.
    publishPhotoMarks([[ADA, { hasAvatar: false, revision: 2, spaceId: "space" }]]);
    publishPhotoMarks([[ADA, { hasAvatar: true, revision: 2, spaceId: "space" }]]);
    expect(photoMarks.getState().marks[ADA]).toEqual({ hasAvatar: true, revision: 2, spaceId: "space" });
    publishPhotoMarks([[ADA, { hasAvatar: false, revision: 2, spaceId: null }]]);
    expect(photoMarks.getState().marks[ADA]).toEqual({ hasAvatar: false, revision: 2, spaceId: null });
  });

  it("never let another Space's equal-revision card override, nor an older one", () => {
    const known = { hasAvatar: true, revision: 2, spaceId: null };
    expect(replacesPhotoMark(known, { hasAvatar: false, revision: 2, spaceId: "space" })).toBe(false);
    expect(replacesPhotoMark({ ...known, spaceId: "one" }, { hasAvatar: false, revision: 2, spaceId: "two" })).toBe(false);
    expect(replacesPhotoMark(known, { hasAvatar: false, revision: 1, spaceId: null })).toBe(false);
    expect(replacesPhotoMark(known, { hasAvatar: true, revision: 2, spaceId: null })).toBe(false);
    expect(replacesPhotoMark(known, { hasAvatar: true, revision: 3, spaceId: "space" })).toBe(true);
    expect(replacesPhotoMark(undefined, known)).toBe(true);
  });

  it("replace the marks object only when a mark changed, so untouched avatars stay put", () => {
    publishPhotoMarks([[ADA, { hasAvatar: true, revision: 3, spaceId: null }]]);
    const before = photoMarks.getState().marks;
    publishPhotoMarks([[ADA, { hasAvatar: true, revision: 3, spaceId: null }]]);
    publishPhotoMarks([[ADA, { hasAvatar: false, revision: 1, spaceId: null }]]);
    expect(photoMarks.getState().marks).toBe(before);
    publishPhotoMarks([[BOB, { hasAvatar: true, revision: 1, spaceId: null }]]);
    expect(photoMarks.getState().marks).not.toBe(before);
    expect(photoMarks.getState().marks[ADA]).toBe(before[ADA]);
  });

  it("start over when the canonical snapshot is another account's", () => {
    feedPhotoMarks({ kind: "ready", snapshot: snapshot(profile(1, true), [contact(ADA, "accepted", { hasAvatar: true, revision: 2 })]) });
    expect(Object.keys(photoMarks.getState().marks).sort()).toEqual([ME, ADA]);

    const other = "f".repeat(64);
    feedPhotoMarks({ kind: "ready", snapshot: snapshot(profile(9, false), [], other) });
    expect(Object.keys(photoMarks.getState().marks)).toEqual([other]);
    // A snapshot that is not ready changes nothing.
    feedPhotoMarks({ kind: "loading" });
    expect(Object.keys(photoMarks.getState().marks)).toEqual([other]);
  });
});

function Probe({ accountId }: { accountId: string }) {
  return <span data-url={usePersonPhoto(accountId) ?? "none"} />;
}

const urlOf = (accountId: string) =>
  /data-url="([^"]*)"/u.exec(renderToStaticMarkup(<Probe accountId={accountId} />))?.[1];

/** Retains `accountId` at `revision` as a view does and lets the read finish. */
async function showPhoto(accountId: string, revision: number): Promise<() => void> {
  const release = personPhotoLoader.retain(accountId, String(revision), accountId);
  await vi.advanceTimersByTimeAsync(0);
  return release;
}

describe("usePersonPhoto", () => {
  it("shows nothing for an account with no mark, one without a photo, and an id that is none", async () => {
    vi.mocked(readProfileAvatar).mockResolvedValue({ bytes: PNG.buffer, mediaType: "image/png" });
    publishPhotoMarks([[BOB, { hasAvatar: false, revision: 1, spaceId: null }]]);
    expect(urlOf(ADA)).toBe("none");
    expect(urlOf(BOB)).toBe("none");
    expect(urlOf("short")).toBe("none");
    expect(readProfileAvatar).not.toHaveBeenCalled();
  });

  it("shows the read photo's object URL once a view has loaded it, keyed by the revision", async () => {
    vi.mocked(readProfileAvatar).mockResolvedValue({ bytes: PNG.buffer, mediaType: "image/png" });
    publishPhotoMarks([[ADA, { hasAvatar: true, revision: 3, spaceId: null }]]);
    expect(urlOf(ADA)).toBe("none");
    const release = await showPhoto(ADA, 3);
    expect(urlOf(ADA)).toMatch(/^blob:/u);
    expect(readProfileAvatar).toHaveBeenCalledTimes(1);
    expect(readProfileAvatar).toHaveBeenCalledWith(ADA);

    // The photo is removed: the mark says so at a newer revision, and no old picture shows.
    publishPhotoMarks([[ADA, { hasAvatar: false, revision: 4, spaceId: null }]]);
    expect(urlOf(ADA)).toBe("none");
    release();
  });

  it("reads a photo that the backend no longer holds as none, and a failed read as none too", async () => {
    vi.mocked(readProfileAvatar).mockResolvedValueOnce(null);
    publishPhotoMarks([[ADA, { hasAvatar: true, revision: 3, spaceId: null }]]);
    await showPhoto(ADA, 3);
    expect(urlOf(ADA)).toBe("none");

    vi.mocked(readProfileAvatar).mockRejectedValue({ code: "profile_avatar_unavailable" });
    publishPhotoMarks([[BOB, { hasAvatar: true, revision: 1, spaceId: null }]]);
    await showPhoto(BOB, 1);
    expect(urlOf(BOB)).toBe("none");
    // The failure is retried after a delay; a later success shows.
    vi.mocked(readProfileAvatar).mockResolvedValue({ bytes: PNG.buffer, mediaType: "image/png" });
    await vi.advanceTimersByTimeAsync(1_000);
    expect(urlOf(BOB)).toMatch(/^blob:/u);
  });
});

describe("HubAvatar", () => {
  it("shows a person's photo instead of their initials, keyed by its seed", async () => {
    vi.mocked(readProfileAvatar).mockResolvedValue({ bytes: PNG.buffer, mediaType: "image/png" });
    publishPhotoMarks([[ADA, { hasAvatar: true, revision: 3, spaceId: null }]]);
    const before = renderToStaticMarkup(<HubAvatar seed={ADA} name="Ada Lovelace" />);
    expect(before).toContain("AL");
    expect(before).not.toContain("<img");

    const release = await showPhoto(ADA, 3);
    const after = renderToStaticMarkup(<HubAvatar seed={ADA} name="Ada Lovelace" />);
    expect(after).toMatch(/<img[^>]*src="blob:/u);
    expect(after).not.toContain(">AL<");
    // Someone else with no photo keeps their initials.
    expect(renderToStaticMarkup(<HubAvatar seed={BOB} name="Bob" />)).toContain("B");
    expect(renderToStaticMarkup(<HubAvatar seed={BOB} name="Bob" />)).not.toContain("<img");
    release();
  });

  it("lets an explicit picture win over the profile photo", async () => {
    vi.mocked(readProfileAvatar).mockResolvedValue({ bytes: PNG.buffer, mediaType: "image/png" });
    publishPhotoMarks([[ADA, { hasAvatar: true, revision: 3, spaceId: null }]]);
    const release = await showPhoto(ADA, 3);
    const html = renderToStaticMarkup(<HubAvatar seed={ADA} name="Ada" image="blob:draft" />);
    expect(html).toContain('src="blob:draft"');
    release();
  });
});
