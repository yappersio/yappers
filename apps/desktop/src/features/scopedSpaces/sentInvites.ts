// "Invites you sent" (test round T69), pure: the targeted invites this account signed in a Space
// (`scoped_targeted_invites`), merged with the codes for one person this device still shares
// (`space_short_codes`) and with what this session saw become of each invite's message.
//
// What a row may claim:
// - Its state is the signed invite's current effect as the native read judged it, re-judged only
//   for an expiry that passed since. A code whose invite the read has not reached (yet) is
//   `unknown`, never revoked or valid.
// - Its person is the signed invite's target. A code without a signed row may borrow the person
//   this device wrote down when it made the code (`personCodes.ts`), only for the same Space and
//   the same expiry; else the person stays unknown.
// - Its message is `queued` or `delivered` only from this session's own send evidence; issuing an
//   invite proves nothing about its message, so anything else is "delivery unknown".

import type { SpaceShortCode } from "../../bridge/shortCodesBridge";
import type {
  TargetedInviteLifecycle,
  TargetedInviteRow,
  TargetedInvitesBinding,
} from "../../bridge/scopedTargetedInvitesBridge";
import type { CanonicalState } from "../../state/canonical/canonicalStore";
import { appLockCovers, type AppLockState } from "../lock/appLockStore";

import type { InviteDelivery } from "./inviteFlow";
import type { PersonCodeBook } from "./personCodes";
import { scopedSpaceCapabilities } from "./scopedSpaceCapabilities";
import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import type { ScopedSpaceQueryState } from "./scopedSpaceQueryStore";

export type SentInviteState = TargetedInviteLifecycle | "unknown";
export type SentInviteDelivery = InviteDelivery["status"] | "unknown";

export interface SentInvite {
  inviteOperationId: string;
  /** The person the invite is for; `null` when nothing proves who. */
  targetAccountId: string | null;
  /** Signed by the issuing device; `null` for a code the read has not reached. */
  issuedAtMs: number | null;
  expiresAtMs: number;
  state: SentInviteState;
  /** A code for one person this device still shares for the invite. */
  code: string | null;
  delivery: SentInviteDelivery;
  canRevoke: boolean;
}

export interface SentInviteSources {
  spaceId: string;
  rows: readonly TargetedInviteRow[];
  codes: readonly SpaceShortCode[];
  book: PersonCodeBook;
  delivery: Readonly<Record<string, InviteDelivery>>;
  nowMs: number;
}

/** Every invite to list, the signed ones newest first, then the codes the read has not reached. */
export function sentInvites(sources: SentInviteSources): SentInvite[] {
  const { spaceId, rows, book, delivery, nowMs } = sources;
  // An invite's code always ends with the invite.
  const codes = new Map<string, SpaceShortCode & { expiresAtMs: number }>();
  for (const code of sources.codes) {
    if (
      code.spaceId !== spaceId ||
      code.inviteOperationId === null ||
      code.expiresAtMs === null ||
      code.expiresAtMs <= nowMs
    ) {
      continue;
    }
    const kept = codes.get(code.inviteOperationId);
    if (kept === undefined || code.expiresAtMs > kept.expiresAtMs) {
      codes.set(code.inviteOperationId, { ...code, expiresAtMs: code.expiresAtMs });
    }
  }
  const deliveryOf = (id: string): SentInviteDelivery => delivery[id]?.status ?? "unknown";
  const signed = [...rows]
    .sort((left, right) => right.issuedAtMs - left.issuedAtMs)
    .map((row): SentInvite => {
      const state =
        row.lifecycle === "available" && nowMs >= row.expiresAtMs ? "expired" : row.lifecycle;
      const code = codes.get(row.inviteOperationId);
      codes.delete(row.inviteOperationId);
      return {
        inviteOperationId: row.inviteOperationId,
        targetAccountId: row.targetAccountId,
        issuedAtMs: row.issuedAtMs,
        expiresAtMs: row.expiresAtMs,
        state,
        code: state === "available" ? (code?.code ?? null) : null,
        delivery: deliveryOf(row.inviteOperationId),
        canRevoke: state === "available",
      };
    });
  const unread = [...codes.values()]
    .sort((left, right) => right.expiresAtMs - left.expiresAtMs)
    .map((code): SentInvite => {
      const id = code.inviteOperationId ?? "";
      const hint = book[id];
      const known = hint !== undefined && hint.spaceId === spaceId && hint.expiresAtMs === code.expiresAtMs;
      return {
        inviteOperationId: id,
        targetAccountId: known ? hint.accountId : null,
        issuedAtMs: null,
        expiresAtMs: code.expiresAtMs,
        state: "unknown",
        code: code.code,
        delivery: deliveryOf(id),
        canRevoke: true,
      };
    });
  return [...signed, ...unread];
}

/** The reader the list is read for: the account and this device, while the account is ready. */
export function sentInvitesBinding(
  canonical: CanonicalState,
  spaceId: string,
): TargetedInvitesBinding | null {
  const load = canonical.loadState;
  if (load.kind !== "ready" || load.snapshot.account.state !== "ready") return null;
  const account = load.snapshot.account;
  return {
    accountId: account.accountId,
    localDeviceId: account.deviceId,
    localDeviceGeneration: account.deviceGeneration,
    spaceId,
  };
}

/**
 * Whether `expected` may still read the list, as one key: the same account, device and generation,
 * the app not locked, and a member of the Space holding `invite`. `null` without authority; any
 * change of the key drops what was read for the old one.
 */
export function sentInvitesAuthority(
  expected: TargetedInvitesBinding,
  canonical: CanonicalState,
  lock: AppLockState,
  spaces: ScopedSpaceQueryState,
): string | null {
  if (appLockCovers(lock)) return null;
  const actual = sentInvitesBinding(canonical, expected.spaceId);
  if (
    actual === null ||
    actual.accountId !== expected.accountId ||
    actual.localDeviceId !== expected.localDeviceId ||
    actual.localDeviceGeneration !== expected.localDeviceGeneration ||
    spaces.accountId !== expected.accountId
  ) {
    return null;
  }
  const entry = spaces.entries[SCOPED_SPACE_LIST_KEY];
  const space =
    entry?.kind === "spaceList" ? entry.spaces.find((item) => item.spaceId === expected.spaceId) : null;
  if (space == null || !space.isMember || !scopedSpaceCapabilities(space).invite) return null;
  return [
    actual.accountId,
    actual.localDeviceId,
    actual.localDeviceGeneration,
    actual.spaceId,
    [...space.permissions].sort().join(","),
  ].join(":");
}
