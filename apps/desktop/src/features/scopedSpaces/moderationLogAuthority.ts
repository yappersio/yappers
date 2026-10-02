import type { ModerationLogBinding } from "../../bridge/scopedModerationLogBridge";
import type { CanonicalState } from "../../state/canonical/canonicalStore";
import { appLockCovers, type AppLockState } from "../lock/appLockStore";
import { scopedSpaceCapabilities } from "./scopedSpaceCapabilities";
import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import type { ScopedSpaceQueryState } from "./scopedSpaceQueryStore";

export function moderationLogBinding(canonical: CanonicalState, spaceId: string): ModerationLogBinding | null {
  const load = canonical.loadState;
  if (load.kind !== "ready" || load.snapshot.account.state !== "ready" || load.snapshot.account.backupPending) return null;
  const account = load.snapshot.account;
  return { accountId: account.accountId, localDeviceId: account.deviceId,
    localDeviceGeneration: account.deviceGeneration, spaceId };
}
export function moderationLogAuthority(expected: ModerationLogBinding, canonical: CanonicalState,
  lock: AppLockState, spaces: ScopedSpaceQueryState): string | null {
  if (appLockCovers(lock)) return null;
  const actual = moderationLogBinding(canonical, expected.spaceId);
  if (actual === null || actual.accountId !== expected.accountId || actual.localDeviceId !== expected.localDeviceId ||
    actual.localDeviceGeneration !== expected.localDeviceGeneration || spaces.accountId !== expected.accountId) return null;
  const entry = spaces.entries[SCOPED_SPACE_LIST_KEY];
  const space = entry?.kind === "spaceList" ? entry.spaces.find((item) => item.spaceId === expected.spaceId) : null;
  if (space == null || !space.isMember || !scopedSpaceCapabilities(space).moderationLog) return null;
  return `${actual.accountId}:${actual.localDeviceId}:${actual.localDeviceGeneration}:${actual.spaceId}:${[...space.permissions].sort().join(",")}`;
}
