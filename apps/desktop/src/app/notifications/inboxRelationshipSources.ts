import {
  contactKnownName, memberNamesFromEntries, selectMemberEntries, type MemberNameEntry,
} from "../../features/people/personName";
import { shallow } from "zustand/shallow";
import type { AppSnapshot, ContactSnapshot, DeviceSnapshot } from "../../bridge/backend";
import type { AppInvalidatedEvent } from "../../bridge/stateEvents";
import { backupBuddyStore } from "../../features/backup/backupBuddyStore";
import { backupIsStale } from "../../features/backup/backupBuddyModel";
import { scopedJoinsStore } from "../../features/scopedSpaces/scopedJoins";
import { fetchScopedJoinRequests } from "../../features/scopedSpaces/scopedSpaceQueries";
import {
  scopedSpaceQueryStore,
} from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { diffBuddyPicks, parseBuddyObservations } from "./buddyPickDiff";
import { inboxStore, rememberInboxObservation, resolveInbox, setBuddyNudge } from "./inboxStore";
import type { InboxFacts } from "./inboxModel";
import * as diff from "./inboxSourceDiffs";
import {
  suppressedInboxEvent,
  type InboxSourceContext,
  type ReadyInboxAccount,
} from "./inboxSourceContext";
/** Contacts, device security, backup and source-resolution authority. */
export function createInboxRelationshipSources(
  context: InboxSourceContext,
  joinsFacts: Record<string, string[]>,
) {
  const { accountId, changed, emit, view } = context;
  const saved = inboxStore.getState().document.ext;
  let beforeContacts: readonly ContactSnapshot[] | null = null;
  let nameContacts: readonly ContactSnapshot[] | null = null;
  let nameEntries: readonly MemberNameEntry[] = [];
  let beforeDevices = Array.isArray(saved.observedDevices)
    ? saved.observedDevices
        .filter((item): item is DeviceSnapshot => {
          if (!item || typeof item !== "object") return false;
          const row = item as Partial<DeviceSnapshot>;
          return (
            typeof row.deviceId === "string" &&
            typeof row.deviceGeneration === "number" &&
            typeof row.isLocal === "boolean" &&
            typeof row.status === "string"
          );
        })
        .slice(0, 500)
    : null;
  let beforeBuddies = parseBuddyObservations(saved.buddyEpisodes);
  let buddyBaselineTaken = false;
  let staleBefore: boolean | undefined;
  let degraded = false,
    firstSnapshot = true;
  let names = new Map<string, string>(),
    friends = new Set<string>();
  let contactFacts: InboxFacts["contacts"] = {},
    backupFacts: InboxFacts = {};
  const fetchedJoins = new Map<string, number>();

  function readContactSource(account: ReadyInboxAccount, now: number) {
    const inbox = inboxStore.getState();
    const entries = selectMemberEntries(scopedSpaceQueryStore.getState().entries);
    if (nameContacts !== account.contacts || !shallow(nameEntries, entries)) {
      const members = memberNamesFromEntries(entries);
      names = new Map(members);
      for (const contact of account.contacts) {
        names.set(contact.accountId, contactKnownName(contact, members));
      }
      nameContacts = account.contacts;
      nameEntries = entries;
    }
    if (beforeContacts !== account.contacts) {
      friends = new Set(
        account.contacts
          .filter((contact) => contact.state === "accepted")
          .map((contact) => contact.accountId),
      );
      contactFacts = Object.fromEntries(
        account.contacts.map((contact) => [contact.accountId, contact]),
      );
      const outgoing = Array.isArray(saved.outgoingRequests)
        ? saved.outgoingRequests
            .filter((item): item is { peer: string; requestId: string } => {
              if (!item || typeof item !== "object") return false;
              const row = item as { peer?: unknown; requestId?: unknown };
              return typeof row.peer === "string" && typeof row.requestId === "string";
            })
            .slice(0, 500)
        : [];
      for (const event of diff.diffContactRequests(
        beforeContacts,
        account.contacts,
        outgoing,
        names,
        now,
      ))
        emit(event, beforeContacts === null && event.kind === "friendRequest");
      if (!inbox.readFailed && !inbox.document.firstFriendSeen && friends.size) {
        setBuddyNudge(
          beforeContacts === null || beforeContacts.some((c) => c.state === "accepted"),
        );
      }
      beforeContacts = account.contacts;
      rememberInboxObservation(
        "outgoingRequests",
        account.contacts
          .filter(
            (contact) => contact.state === "pending" && !contact.canAccept && contact.requestId,
          )
          .slice(0, 500)
          .map((contact) => ({ peer: contact.accountId, requestId: contact.requestId, ext: {} })),
      );
    }
  }

  function readDeviceSource(account: ReadyInboxAccount, now: number) {
    if (beforeDevices !== account.devices.items) {
      for (const event of diff.diffDevices(beforeDevices, account.devices.items, now)) {
        if (!suppressedInboxEvent(event, accountId)) emit(event);
      }
      beforeDevices = account.devices.items;
      rememberInboxObservation("observedDevices", account.devices.items.slice(0, 500));
    }
  }

  function readNetworkSource(snapshot: AppSnapshot, now: number) {
    if (diff.changedSource(changed, snapshot)) {
      const next = snapshot.backend.network.state === "error";
      for (const event of diff.diffDegraded(degraded, next, now)) emit(event, firstSnapshot);
      degraded = next;
      firstSnapshot = false;
    }
  }

  function readJoinSource() {
    const inbox = inboxStore.getState();
    const joins = scopedJoinsStore.getState();
    if (joins.accountId === accountId && joins.read && diff.changedSource(changed, joins.read)) {
      for (const entry of joins.read.counts) {
        if (fetchedJoins.get(entry.spaceId) === entry.count) continue;
        fetchedJoins.set(entry.spaceId, entry.count);
        void fetchScopedJoinRequests(scopedSpaceQueryStore, entry.spaceId).catch(() =>
          fetchedJoins.delete(entry.spaceId),
        );
      }
      for (const item of inbox.document.items) {
        if (item.source.type !== "join") continue;
        const space = item.source.space;
        if (!joins.read.counts.some((entry) => entry.spaceId === space && entry.count > 0)) {
          joinsFacts[space] = [];
        }
      }
    }
  }

  function readBackupSource(now: number) {
    const backup = backupBuddyStore.getState();
    if (
      backup.accountId === accountId &&
      backup.status &&
      diff.changedSource(changed, backup.status)
    ) {
      const stale = backupIsStale(backup.status, now);
      backupFacts = {
        buddies: Object.fromEntries(backup.status.buddies.map((buddy) => [buddy.accountId, buddy])),
        verifiedBackup:
          backup.status.enabled &&
          !stale &&
          backup.status.buddies.some(
            (buddy) => buddy.trusted && buddy.trustsBack && buddy.verifiedAtMs !== null,
          ),
      };
      const picks = diffBuddyPicks(
        beforeBuddies,
        backup.status.buddies,
        names,
        now,
        buddyBaselineTaken ? "live" : "baseline",
      );
      // A valid empty snapshot is also a baseline. An unseen peer arriving
      // afterwards is a live pick, even though it has no persisted episode.
      buddyBaselineTaken = true;
      beforeBuddies = picks.observed;
      rememberInboxObservation("buddyEpisodes", picks.observed);
      for (const { event, quiet } of picks.events) emit(event, quiet);
      const episode = Math.max(0, ...backup.status.buddies.map((buddy) => buddy.verifiedAtMs ?? 0));
      for (const result of diff.diffBackupStale(staleBefore, stale, episode, now)) {
        emit(result.event, result.quiet);
      }
      staleBefore = stale;
    }
  }

  function reconcileSources(otherFacts: InboxFacts) {
    const inbox = inboxStore.getState();
    const backup = backupBuddyStore.getState();
    const joins = scopedJoinsStore.getState();
    const currentView = view?.();
    const resolvedStatuses = new Set<string>(),
      viewedStatuses = new Set<string>();
    for (const item of inbox.document.items) {
      if (item.source.type !== "status") continue;
      if (item.kind === "deliveryDegraded" && !degraded) resolvedStatuses.add(item.source.key);
      if (
        item.kind === "backupStale" &&
        backup.status &&
        (!backup.status.enabled || !backup.status.buddies.some((buddy) => buddy.trusted))
      )
        resolvedStatuses.add(item.source.key);
      if (
        currentView?.attended &&
        [
          "friendAccepted",
          "deviceAdded",
          "deviceRemoved",
          "accountRestored",
          "downloadComplete",
          "downloadFailed",
          "updateAvailable",
          "backupFound",
        ].includes(item.kind) &&
        (currentView.pathname === item.source.route ||
          currentView.pathname.startsWith(`${item.source.route}/`))
      )
        viewedStatuses.add(item.source.key);
    }
    resolveInbox({
      contacts: contactFacts,
      joins: joinsFacts,
      ...otherFacts,
      ...backupFacts,
      ownJoins: joins.read
        ? Object.fromEntries(
            joins.read.pending.map((join) => [
              join.spaceId,
              { requestedAt: join.requestedAtMs, status: join.status },
            ]),
          )
        : undefined,
      viewedSpace: currentView?.attended
        ? /^\/spaces\/([a-f0-9]{64})(?:\/|$)/.exec(currentView.pathname)?.[1]
        : undefined,
      viewedSpaceList: currentView?.attended && currentView.pathname === "/spaces",
      resolvedStatuses: new Set([
        ...resolvedStatuses,
        ...(otherFacts.resolvedStatuses ?? []),
      ]),
      viewedStatuses,
    });
  }
  return {
    contacts: () => ({ names, friends }),
    read(account: ReadyInboxAccount, snapshot: AppSnapshot, now: number) {
      readContactSource(account, now);
      readDeviceSource(account, now);
      readNetworkSource(snapshot, now);
    },
    readRelated(now: number) {
      readJoinSource();
      readBackupSource(now);
    },
    reconcile: reconcileSources,
    invalidateJoins(event: AppInvalidatedEvent) {
      if (event.full && event.fullCause !== "command") fetchedJoins.clear();
      for (const scope of event.scopes)
        if (scope.kind === "space") fetchedJoins.delete(scope.spaceId);
    },
  };
}
