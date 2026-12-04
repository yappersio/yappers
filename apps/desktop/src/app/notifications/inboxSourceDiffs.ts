import type { ContactSnapshot, DeviceSnapshot } from "../../bridge/backend";
import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import type { ScopedJoinRequestSummary } from "../../bridge/scopedJoinBridge";
import type { ScopedOwnershipOffer } from "../../bridge/scopedRolesBridge";
import type { ScopedReaction } from "../../bridge/scopedMessageDto";
import type { DmCallLogEntry } from "../../bridge/dmCallsBridge";
import { dmCallEndNotice } from "../../features/messages/calls/dmCallModel";
import type { InboxEvent } from "./inboxModel";
import type { InboxKind } from "./inboxRegistry";
import { foreignReactionIncreases } from "./reactionChanges";

export function statusNews(
  kind: InboxKind,
  id: string,
  now: number,
  route: string,
  context = "",
  actor = "",
): InboxEvent {
  return { id, kind, at: now, actor, context, source: { type: "status", key: id, route }, ext: {} };
}

type Contact = Pick<ContactSnapshot, "accountId" | "state" | "canAccept" | "requestId">;
export function diffContactRequests(
  before: readonly Contact[] | null,
  after: readonly Contact[],
  outgoing: readonly { peer: string; requestId: string }[],
  names: ReadonlyMap<string, string>,
  now: number,
): InboxEvent[] {
  const events: InboxEvent[] = [];
  {
    const previousOutgoing =
      before === null
        ? outgoing
        : before
            .filter(
              (contact) => contact.state === "pending" && !contact.canAccept && contact.requestId,
            )
            .map((contact) => ({ peer: contact.accountId, requestId: contact.requestId! }));
    const current = new Map(after.map((contact) => [contact.accountId, contact]));
    for (const previous of previousOutgoing) {
      const contact = current.get(previous.peer);
      if (contact?.state === "accepted")
        events.push({
          ...statusNews(
            "friendAccepted",
            `friend-accepted:${contact.accountId}:${previous.requestId}`,
            now,
            "/people",
            "",
            names.get(contact.accountId),
          ),
          ext: { actorId: contact.accountId },
        });
    }
  }
  for (const contact of after) {
    if (contact.state !== "pending" || !contact.canAccept || !contact.requestId) continue;
    events.push({
      id: `friend:${contact.accountId}:${contact.requestId}`,
      kind: "friendRequest",
      at: now,
      actor: names.get(contact.accountId) ?? "",
      context: "",
      source: { type: "friend", peer: contact.accountId, requestId: contact.requestId },
      ext: {},
    });
  }
  return events;
}

export function diffDevices(
  before: readonly DeviceSnapshot[] | null,
  after: readonly DeviceSnapshot[],
  now: number,
): InboxEvent[] {
  if (!before) return [];
  const events: InboxEvent[] = [];
  const key = (device: DeviceSnapshot) => `${device.deviceId}:${device.deviceGeneration}`;
  const old = new Map(before.map((device) => [key(device), device]));
  const current = new Map(after.map((device) => [key(device), device]));
  for (const device of after) {
    if (device.isLocal) continue;
    const previous = old.get(key(device));
    const kind =
      !previous && device.status === "active"
        ? "deviceAdded"
        : previous && previous.status !== "revoked" && device.status === "revoked"
          ? "deviceRemoved"
          : null;
    if (kind)
      events.push(
        statusNews(
          kind,
          `${kind}:${key(device)}`,
          now,
          "/devices",
          device.name ?? device.platform ?? "",
        ),
      );
  }
  for (const device of before) {
    if (!device.isLocal && device.status === "active" && !current.has(key(device))) {
      events.push(
        statusNews(
          "deviceRemoved",
          `deviceRemoved:${key(device)}`,
          now,
          "/devices",
          device.name ?? device.platform ?? "",
        ),
      );
    }
  }
  return events;
}

export function diffSpaceAccess(
  before: readonly ScopedSpaceSummary[] | null,
  after: readonly ScopedSpaceSummary[],
  now: number,
): InboxEvent[] {
  if (!before) return [];
  const current = new Map(after.map((space) => [space.spaceId, space]));
  return before.flatMap((previous) => {
    const next = current.get(previous.spaceId);
    if (previous.isMember && (!next || !next.isMember))
      return [
        statusNews(
          "spaceRemoved",
          `space-removed:${previous.spaceId}:${now}`,
          now,
          "/spaces",
          previous.name,
        ),
      ];
    if (
      next &&
      (previous.isOwner !== next.isOwner ||
        previous.isAdmin !== next.isAdmin ||
        previous.permissions.join() !== next.permissions.join())
    )
      return [
        statusNews(
          "roleChanged",
          `role:${next.spaceId}:${next.isOwner}:${next.isAdmin}:${next.permissions.join()}`,
          now,
          `/spaces/${next.spaceId}`,
          next.name,
        ),
      ];
    return [];
  });
}

export function diffOwnRole(
  before: string | undefined,
  after: string,
  space: string,
  name: string,
  now: number,
): InboxEvent[] {
  return before !== undefined && before !== after
    ? [statusNews("roleChanged", `roles:${space}:${after}`, now, `/spaces/${space}`, name)]
    : [];
}

/** The one id an open ownership offer's notification and its resolution share. */
export function ownershipOfferNoticeId(space: string, offerId: string): string {
  return `ownership-offer:${space}:${offerId}`;
}

/**
 * The local account's open ownership offers (ADR 0063) that this read has
 * not seen: the first read states every one of them, a later one only the
 * new offers, and every offer that disappeared resolves its notice. The
 * offer carries no time of its own, so the notice is stamped now.
 */
export function diffOwnershipOffers(
  before: ReadonlySet<string> | undefined,
  offers: readonly ScopedOwnershipOffer[],
  space: string,
  name: string,
  actor: string,
  now: number,
): { events: InboxEvent[]; resolved: string[] } {
  const current = new Set(offers.map((offer) => offer.offerId));
  const events = offers
    .filter((offer) => before === undefined || !before.has(offer.offerId))
    .map((offer) =>
      statusNews(
        "ownershipOffered",
        ownershipOfferNoticeId(space, offer.offerId),
        now,
        `/spaces/${space}`,
        name,
        actor,
      ),
    );
  const resolved = before === undefined
    ? []
    : [...before]
        .filter((offerId) => !current.has(offerId))
        .map((offerId) => ownershipOfferNoticeId(space, offerId));
  return { events, resolved };
}

export function diffJoinRequests(
  requests: readonly ScopedJoinRequestSummary[],
  space: string,
  name: string,
  names: ReadonlyMap<string, string>,
  now: number,
): InboxEvent[] {
  return requests.map((request) => ({
    id: `join:${space}:${request.requesterAccountId}:${request.requestedAtMs}`,
    kind: "joinRequest",
    at: now,
    actor: request.displayName ?? names.get(request.requesterAccountId) ?? "",
    context: name,
    source: {
      type: "join",
      space,
      peer: request.requesterAccountId,
      requestedAt: request.requestedAtMs,
    },
    ext: {},
  }));
}

export function diffDownload(
  before: string | undefined,
  after: string,
  bytes: number,
  key: string,
  route: string,
  now: number,
): InboxEvent[] {
  if (
    bytes < 10 * 1024 * 1024 ||
    !before ||
    !["waiting", "pending", "downloading"].includes(before)
  )
    return [];
  const kind =
    after === "available"
      ? "downloadComplete"
      : after === "failed" || after === "invalid"
        ? "downloadFailed"
        : null;
  return kind ? [statusNews(kind, `download:${key}:${kind}`, now, route)] : [];
}

export function diffReactions(
  before: readonly ScopedReaction[] | undefined,
  after: readonly ScopedReaction[],
  key: string,
  route: string,
  now: number,
): InboxEvent[] {
  return foreignReactionIncreases(before, after).map((emoji) =>
    statusNews(
      "reaction",
      `reaction:${key}:${emoji}:${after.find((row) => row.emoji === emoji)?.count}`,
      now,
      route,
    ),
  );
}

export function diffPresence(
  before: ReadonlySet<string> | null,
  after: readonly { id: string; peer: string }[],
  friends: ReadonlySet<string>,
  names: ReadonlyMap<string, string>,
  kind: "voiceActivity" | "screenShare",
  route: string,
  now: number,
): InboxEvent[] {
  if (before === null) return [];
  return after
    .filter((row) => !before.has(row.id) && friends.has(row.peer))
    .map((row) => ({
      ...statusNews(
        kind,
        `${kind}:${row.id}`,
        now,
        route || `/messages/classic/${row.peer}`,
        "",
        names.get(row.peer),
      ),
      ext: { actorId: row.peer },
    }));
}

export function diffCallHistory(
  calls: readonly DmCallLogEntry[],
  seen: ReadonlySet<string>,
  name: string,
  now: number,
): { events: InboxEvent[]; returnedAt: number } {
  return {
    returnedAt: Math.max(
      0,
      ...calls.filter((call) => call.direction === "outgoing").map((call) => call.startedAtMs),
    ),
    events: calls
      .filter((call) => dmCallEndNotice(call) === "missed" && !seen.has(call.callId))
      .map((call) => ({
        id: `missed:${call.callId}`,
        kind: "missedCall",
        at: now,
        actor: name,
        context: "",
        source: {
          type: "call",
          peer: call.peerAccountId,
          callId: call.callId,
          endedAt: call.endedAtMs,
          video: call.video,
        },
        ext: {},
      })),
  };
}

export function diffBackupStale(
  before: boolean | undefined,
  stale: boolean,
  episode: number,
  now: number,
): { event: InboxEvent; quiet: boolean }[] {
  return stale && before !== true
    ? [
        {
          event: statusNews("backupStale", `backup-stale:${episode}`, now, "/settings/privacy?tab=security"),
          quiet: before === undefined,
        },
      ]
    : [];
}

export function diffRelease(
  before: string | null,
  version: string | null,
  now: number,
): InboxEvent[] {
  return version && version !== before
    ? [statusNews("updateAvailable", `update:${version}`, now, "/settings/about", version)]
    : [];
}

export function diffDegraded(before: boolean, degraded: boolean, now: number): InboxEvent[] {
  return degraded && !before
    ? [
        statusNews(
          "deliveryDegraded",
          `delivery-degraded:${Math.floor(now / 86400_000)}`,
          now,
          "/settings/mailbox",
        ),
      ]
    : [];
}

/** Reference identity changes, not inbox writes, admit expensive source diffs. */
export function changedSource<T extends object>(seen: WeakSet<object>, source: T): boolean {
  if (seen.has(source)) return false;
  seen.add(source);
  return true;
}
