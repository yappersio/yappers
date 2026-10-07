import { describe, expect, it } from "vitest";
import { buildPreviewWorld } from "../../../e2e/preview/index.mjs";
import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import { createCanonicalStore } from "../../state/canonical/canonicalStore";
import { createAppLockStore } from "../lock/appLockStore";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import { moderationLogAuthority, moderationLogBinding } from "./moderationLogAuthority";

function fixture(permissions: ScopedPermission[] = ["ban"]) {
  const canonical = createCanonicalStore(), lock = createAppLockStore(), spaces = createScopedSpaceQueryStore();
  canonical.getState().acceptSnapshot(buildPreviewWorld("default").snapshot);
  lock.getState().apply({ passwordSet: false, locked: false, keysSealed: false, retryAtMs: null, seq: 1 });
  const binding = moderationLogBinding(canonical.getState(), "c".repeat(64))!;
  spaces.getState().activateAccount(binding.accountId);
  spaces.getState().replace(SCOPED_SPACE_LIST_KEY, { kind: "spaceList", status: "ready", requestGeneration: 1,
    errorCode: null, syncing: [], spaces: [{ spaceId: binding.spaceId, name: "Club", ownerAccountId: "d".repeat(64),
      isOwner: false, isMember: true, isAdmin: false, permissions, channelCount: 1, avatar: null, archived: false, updateRequired: false }] });
  return { canonical, lock, spaces, binding,
    read: () => moderationLogAuthority(binding, canonical.getState(), lock.getState(), spaces.getState()) };
}
describe("moderation log authority", () => {
  it.each(["delete_others_messages", "kick", "ban", "unban", "moderate_messages"] as const)(
    "allows a current member with only %s", (bit) => expect(fixture([bit]).read()).not.toBeNull());
  it("denies ordinary members and unknown or foreign Space state", () => {
    expect(fixture(["send_message", "view_channel"]).read()).toBeNull();
    const f = fixture(); f.spaces.getState().reset(); expect(f.read()).toBeNull();
    f.spaces.getState().activateAccount("e".repeat(64)); expect(f.read()).toBeNull();
  });
  it("denies lock, nonmember, device generation mismatch and backup-pending state", () => {
    const f = fixture(); f.lock.getState().apply({ passwordSet: true, locked: true, keysSealed: false, retryAtMs: null, seq: 2 });
    expect(f.read()).toBeNull();
    f.lock.getState().apply({ passwordSet: true, locked: false, keysSealed: false, retryAtMs: null, seq: 3 });
    expect(f.read()).not.toBeNull();
    const entry = f.spaces.getState().entries[SCOPED_SPACE_LIST_KEY]!;
    if (entry.kind !== "spaceList") throw new Error("fixture");
    f.spaces.getState().replace(SCOPED_SPACE_LIST_KEY, { ...entry, spaces: [{ ...entry.spaces[0]!, isMember: false }] });
    expect(f.read()).toBeNull();
    f.spaces.getState().replace(SCOPED_SPACE_LIST_KEY, entry);
    const load = f.canonical.getState().loadState;
    if (load.kind !== "ready" || load.snapshot.account.state !== "ready") throw new Error("fixture");
    f.canonical.getState().acceptSnapshot({ ...load.snapshot, revision: load.snapshot.revision + 1,
      account: { ...load.snapshot.account, deviceGeneration: load.snapshot.account.deviceGeneration + 1 } });
    expect(f.read()).toBeNull();
    f.canonical.getState().acceptSnapshot({ ...load.snapshot, revision: load.snapshot.revision + 2,
      account: { ...load.snapshot.account, backupPending: true } });
    expect(f.read()).toBeNull();
  });
});
