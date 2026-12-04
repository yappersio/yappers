import { describe, expect, it } from "vitest";

import { buildPreviewWorld } from "../../../e2e/preview/index.mjs";
import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import type { TargetedInviteRow } from "../../bridge/scopedTargetedInvitesBridge";
import type { SpaceShortCode } from "../../bridge/shortCodesBridge";
import { createCanonicalStore } from "../../state/canonical/canonicalStore";
import { createAppLockStore } from "../lock/appLockStore";

import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { sentInvites, sentInvitesAuthority, sentInvitesBinding, type SentInviteSources } from "./sentInvites";

const SPACE = "c".repeat(64);
const OTHER_SPACE = "e".repeat(64);
const AIKO = "a".repeat(64);
const KENJI = "b".repeat(64);
const NOW = 1_700_000_000_000;
const DAY = 86_400_000;

function id(n: number): string {
  return n.toString(16).padStart(64, "0");
}

function signed(n: number, overrides: Partial<TargetedInviteRow> = {}): TargetedInviteRow {
  return {
    inviteOperationId: id(n),
    targetAccountId: AIKO,
    issuedAtMs: NOW - n * 1000,
    expiresAtMs: NOW + 6 * DAY,
    lifecycle: "available",
    acceptedOperationId: null,
    ...overrides,
  };
}

function code(value: string, invite: number | null, expiresAtMs = NOW + 5 * DAY, spaceId = SPACE): SpaceShortCode {
  return { code: value, spaceId, inviteOperationId: invite === null ? null : id(invite), expiresAtMs, shortCode: null, shortCodeLifetime: null, shortCodeExpiresAtMs: null };
}

function sources(overrides: Partial<SentInviteSources> = {}): SentInviteSources {
  return { spaceId: SPACE, rows: [], codes: [], book: {}, delivery: {}, nowMs: NOW, ...overrides };
}

describe("sentInvites: what each row may claim", () => {
  it("lists the signed invites newest first, with Revoke only while one can still be used", () => {
    const list = sentInvites(
      sources({
        rows: [
          signed(3, { lifecycle: "revoked" }),
          signed(1),
          signed(2, { lifecycle: "used", acceptedOperationId: id(9) }),
        ],
      }),
    );
    expect(list.map((invite) => [invite.inviteOperationId, invite.state, invite.canRevoke])).toEqual([
      [id(1), "available", true],
      [id(2), "used", false],
      [id(3), "revoked", false],
    ]);
  });

  it("calls an invite whose expiry passed since the read expired, never available", () => {
    const [invite] = sentInvites(sources({ rows: [signed(1, { expiresAtMs: NOW })] }));
    expect(invite).toMatchObject({ state: "expired", canRevoke: false });
  });

  it("says nothing about a message without this session's evidence of it", () => {
    const list = sentInvites(
      sources({
        rows: [signed(1), signed(2)],
        delivery: { [id(1)]: { status: "queued", deliveryId: "delivery" } },
      }),
    );
    expect(list.map((invite) => invite.delivery)).toEqual(["queued", "unknown"]);
  });

  it("puts a live code for one person on its signed invite, and the signed person wins", () => {
    const book = { [id(1)]: { accountId: KENJI, spaceId: SPACE, expiresAtMs: NOW + 5 * DAY } };
    const list = sentInvites(sources({ rows: [signed(1)], codes: [code("AAAA-1111", 1)], book }));
    expect(list).toHaveLength(1);
    expect(list[0]).toMatchObject({ targetAccountId: AIKO, code: "AAAA-1111", state: "available" });
  });

  it("lists an old code the read has not reached as unknown, with its written-down person", () => {
    const book = { [id(4)]: { accountId: KENJI, spaceId: SPACE, expiresAtMs: NOW + 5 * DAY } };
    const [invite] = sentInvites(sources({ codes: [code("BBBB-2222", 4)], book }));
    expect(invite).toMatchObject({
      inviteOperationId: id(4),
      targetAccountId: KENJI,
      issuedAtMs: null,
      state: "unknown",
      code: "BBBB-2222",
      canRevoke: true,
    });
  });

  it("keeps the person unknown when the note is for another Space, another expiry, or missing", () => {
    for (const book of [
      { [id(4)]: { accountId: KENJI, spaceId: OTHER_SPACE, expiresAtMs: NOW + 5 * DAY } },
      { [id(4)]: { accountId: KENJI, spaceId: SPACE, expiresAtMs: NOW + 4 * DAY } },
      {},
    ]) {
      const [invite] = sentInvites(sources({ codes: [code("BBBB-2222", 4)], book }));
      expect(invite?.targetAccountId).toBeNull();
    }
  });

  it("leaves out a join link's code, an expired code and another Space's", () => {
    const list = sentInvites(
      sources({
        codes: [code("JOIN-0000", null), code("OLD0-0000", 5, NOW), code("ELSE-0000", 6, NOW + DAY, OTHER_SPACE)],
      }),
    );
    expect(list).toEqual([]);
  });

  it("drops the code of an invite that is no longer usable, but keeps the invite", () => {
    const [invite] = sentInvites(
      sources({ rows: [signed(1, { lifecycle: "unusable" })], codes: [code("AAAA-1111", 1)] }),
    );
    expect(invite).toMatchObject({ state: "unusable", code: null, canRevoke: false });
  });
});

function fixture(permissions: ScopedPermission[] = ["invite"]) {
  const canonical = createCanonicalStore();
  const lock = createAppLockStore();
  const spaces = createScopedSpaceQueryStore();
  canonical.getState().acceptSnapshot(buildPreviewWorld("default").snapshot);
  lock.getState().apply({ passwordSet: false, locked: false, keysSealed: false, retryAtMs: null, seq: 1 });
  const binding = sentInvitesBinding(canonical.getState(), SPACE);
  if (binding === null) throw new Error("fixture");
  spaces.getState().activateAccount(binding.accountId);
  spaces.getState().replace(SCOPED_SPACE_LIST_KEY, {
    kind: "spaceList",
    status: "ready",
    requestGeneration: 1,
    errorCode: null,
    syncing: [],
    spaces: [
      {
        spaceId: SPACE,
        name: "Club",
        ownerAccountId: "d".repeat(64),
        isOwner: false,
        isMember: true,
        isAdmin: false,
        permissions,
        channelCount: 1,
        avatar: null,
        archived: false,
        keysNeedUpdate: false,
      },
    ],
  });
  return {
    canonical,
    lock,
    spaces,
    binding,
    read: () => sentInvitesAuthority(binding, canonical.getState(), lock.getState(), spaces.getState()),
  };
}

describe("sentInvitesAuthority: who may read the list", () => {
  it("allows a current member holding invite, and no one else", () => {
    expect(fixture().read()).not.toBeNull();
    expect(fixture(["send_message", "ban"]).read()).toBeNull();
  });

  it("denies a locked app, a former member, another device generation or account", () => {
    const f = fixture();
    const before = f.read();
    f.lock.getState().apply({ passwordSet: true, locked: true, keysSealed: false, retryAtMs: null, seq: 2 });
    expect(f.read()).toBeNull();
    f.lock.getState().apply({ passwordSet: true, locked: false, keysSealed: false, retryAtMs: null, seq: 3 });
    expect(f.read()).toBe(before);
    const entry = f.spaces.getState().entries[SCOPED_SPACE_LIST_KEY];
    if (entry?.kind !== "spaceList") throw new Error("fixture");
    f.spaces.getState().replace(SCOPED_SPACE_LIST_KEY, {
      ...entry,
      spaces: entry.spaces.map((space) => ({ ...space, isMember: false })),
    });
    expect(f.read()).toBeNull();
    f.spaces.getState().replace(SCOPED_SPACE_LIST_KEY, entry);
    const load = f.canonical.getState().loadState;
    if (load.kind !== "ready" || load.snapshot.account.state !== "ready") throw new Error("fixture");
    f.canonical.getState().acceptSnapshot({
      ...load.snapshot,
      revision: load.snapshot.revision + 1,
      account: { ...load.snapshot.account, deviceGeneration: load.snapshot.account.deviceGeneration + 1 },
    });
    expect(f.read()).toBeNull();
    f.spaces.getState().activateAccount("f".repeat(64));
    expect(f.read()).toBeNull();
  });

  it("changes its key when the permissions change, so a read for the old ones never lands", () => {
    const f = fixture(["invite"]);
    const before = f.read();
    const more: ScopedPermission[] = ["invite", "kick"];
    const entry = f.spaces.getState().entries[SCOPED_SPACE_LIST_KEY];
    if (entry?.kind !== "spaceList") throw new Error("fixture");
    f.spaces.getState().replace(SCOPED_SPACE_LIST_KEY, {
      ...entry,
      spaces: entry.spaces.map((space) => ({ ...space, permissions: more })),
    });
    expect(f.read()).not.toBeNull();
    expect(f.read()).not.toBe(before);
  });
});
