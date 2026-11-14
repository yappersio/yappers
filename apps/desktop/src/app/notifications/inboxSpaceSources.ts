import { groupDataSnapshot } from "../../features/groups/groupData";
import { readChatPreferences } from "../../features/groups/chatPreferences";
import { CatchUpQueue } from "../../features/messages/catchUpQueue";
import {
  scopedSpaceQueryStore,
  type ScopedQueryEntry,
} from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { SCOPED_SPACE_LIST_KEY } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { scopedBlockedAuthors } from "../../features/scopedSpaces/scopedTimelineAdapter";
import { scopedChannelMessages, scopedChannelReadMarker } from "../../bridge/scopedMessagesBridge";
import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import type { AppInvalidatedEvent } from "../../bridge/stateEvents";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { inboxStore, resolveInbox } from "./inboxStore";
import { MentionBackfillPlan, backfillChannels } from "./mentionBackfillPlan";
import { channelLookState, channelLookVersion } from "./channelLookActivity";
import { groupNotificationsSilent } from "./groupNotificationPolicy";
import { backfillMentions } from "./mentionBackfill";
import { notificationLevelsStore, spaceNotificationLevel } from "./notificationLevels";
import {
  isChannelMuted,
  isSpaceMuted,
  notificationPreferencesStore,
} from "./notificationPreferences";
import * as diff from "./inboxSourceDiffs";
import { pruneInboxSpaceBaselines, readableInboxSpaceSources } from "./inboxSpaceBaselines";
import {
  suppressedInboxEvent,
  type InboxSourceContext,
  type InboxSourceContacts,
} from "./inboxSourceContext";
const READ_MARKER_BATCH = 10;
/** Bounded Space catch-up and changed-entry Space projections. */
export function createInboxSpaceSources(
  context: InboxSourceContext,
  contacts: () => InboxSourceContacts,
  joinsFacts: Record<string, string[]>,
  readChannelMessages: (entry: Extract<ScopedQueryEntry, { kind: "messages" }>) => void,
) {
  const { accountId, startedAt, changed, emit, allowed, spaceName, schedule, active } = context;
  let beforeSpaces: readonly ScopedSpaceSummary[] | null = null;
  const ownNames = new Map<string, string>(),
    rolesSeen = new Map<string, string>();
  const offersSeen = new Map<string, Set<string>>();
  const resolvedOffers = new Set<string>();
  const voiceSeen = new Map<string, Set<string>>();
  const markerFlights = new Map<string, Promise<string | null>>();
  const pendingMarkers = new Set<string>();
  const cursors: Record<string, string | null> = {};
  const baselines = { ownNames, rolesSeen, voiceSeen, cursors };
  const backfillPlan = new MentionBackfillPlan(channelLookVersion());
  function marker(space: string, channel: string): Promise<string | null> {
    const key = `${space}/${channel}`;
    const held = markerFlights.get(key);
    if (held) return held;
    const flight = scopedChannelReadMarker(space, channel)
      .then((cursor) => {
        const query = scopedSpaceQueryStore.getState();
        // A marker answers for the backend's account: stale once either store switched.
        if (
          active() &&
          inboxStore.getState().accountId === accountId &&
          query.accountId === accountId
        ) {
          // Only a channel still readable keeps a baseline; an evicted or hidden one has none.
          if (readableInboxSpaceSources(query, accountId).channels.has(key)) cursors[key] = cursor;
          resolveInbox({ channelCursors: { [key]: cursor } });
        }
        return cursor;
      })
      .finally(() => {
        markerFlights.delete(key);
        if (active() && pendingMarkers.size) schedule();
      });
    markerFlights.set(key, flight);
    return flight;
  }
  function invalidateReadMarkers(event: AppInvalidatedEvent) {
    // Manual reads and admitted own posts publish SpaceList when they advance
    // the local marker. That does not refresh cached channel unread counts.
    // Channel-only arrivals keep their live-look/backfill path and add no
    // marker IPC. A channel read live publishes SpaceList for each message it
    // marks, though: each read pass then re-reads up to 10 of these markers.
    if (
      !(event.full && event.fullCause !== "command") &&
      !event.scopes.some((scope) => scope.kind === "spaceList")
    )
      return;
    for (const item of inboxStore.getState().document.items) {
      if (item.outcome || item.source.type !== "channel") continue;
      const { space, channel } = item.source;
      pendingMarkers.add(`${space}/${channel}`);
    }
  }
  function refreshReadMarkers(unresolved: ReadonlySet<string>) {
    if (pendingMarkers.size === 0) return;
    let admitted = 0;
    for (const key of pendingMarkers) {
      if (!unresolved.has(key)) {
        pendingMarkers.delete(key);
        continue;
      }
      // Retain a dirty key until the older read settles: sharing that older
      // flight alone could miss the advance that invalidated it.
      if (markerFlights.has(key)) continue;
      if (admitted === READ_MARKER_BATCH || markerFlights.size >= READ_MARKER_BATCH) {
        break;
      }
      pendingMarkers.delete(key);
      admitted++;
      const [space, channel] = key.split("/");
      void marker(space, channel).catch(() => {});
    }
  }
  const backfill = new CatchUpQueue(
    async (key) => {
      const [space, channel] = key.split("/");
      const prefs = notificationPreferencesStore.getState().preferences;
      const groupData = groupDataSnapshot();
      const group =
        groupData.accountId === accountId
          ? groupData.groups.find((row) => row.groupId === space && row.textChannelId === channel)
          : null;
      if (groupNotificationsSilent(group, readChatPreferences(accountId).muted)) return;
      // An archived or left Space or a hidden channel costs no marker read or page fetch, as
      // live looks skip it, and one that becomes so during those reads emits nothing.
      const readable = () =>
        readableInboxSpaceSources(scopedSpaceQueryStore.getState(), accountId).channels.has(key);
      if (!readable()) return;
      if (
        !active() ||
        inboxStore.getState().readFailed ||
        !allowed("mention") ||
        isSpaceMuted(prefs, space) ||
        isChannelMuted(prefs, space, channel) ||
        spaceNotificationLevel(prefs, notificationLevelsStore.getState(), space) === "nothing"
      )
        return;
      const load = canonicalStore.getState().loadState;
      if (load.kind !== "ready" || load.snapshot.account.state !== "ready") return;
      const account = load.snapshot.account;
      const cursor = await marker(space, channel);
      const page = (await scopedChannelMessages(space, channel, null, 20)).messages;
      if (!active() || !readable()) return;
      const channels = Object.values(scopedSpaceQueryStore.getState().entries).find(
        (entry) => entry.kind === "channels" && entry.spaceId === space,
      );
      const name =
        channels?.kind === "channels"
          ? (channels.channels.find((row) => row.channelId === channel)?.name ?? "")
          : "";
      const events = backfillMentions({
        page,
        cursor,
        account: accountId,
        names: [account.profile?.displayName ?? null, ownNames.get(space) ?? null],
        blocked: scopedBlockedAuthors(account.contacts),
        space,
        channel,
        context: `${name} / ${spaceName(space)}`,
        now: Date.now(),
        startedAt,
      });
      for (const event of events) emit(event, true);
    },
    () => Date.now(),
  );
  backfill.setOpen(true);

  function readMemberRoles(entry: Extract<ScopedQueryEntry, { kind: "members" }>, now: number) {
    if (!diff.changedSource(changed, entry.members)) return;

    const own = entry.members.find((member) => member.accountId === accountId);
    if (own) {
      if (own.displayName) ownNames.set(entry.spaceId, own.displayName);
      const key = `${own.isOwner}:${own.isAdmin}:${own.roleIds.join()}`;
      for (const event of diff.diffOwnRole(
        rolesSeen.get(entry.spaceId),
        key,
        entry.spaceId,
        spaceName(entry.spaceId),
        now,
      )) {
        if (!suppressedInboxEvent(event, accountId)) emit(event);
      }
      rolesSeen.set(entry.spaceId, key);
    }
  }

  /** The owner's name for `space` from its loaded member row, else a friend's name. */
  function ownerName(
    space: string,
    entries: readonly ScopedQueryEntry[],
  ): string {
    const members = entries.find(
      (entry): entry is Extract<ScopedQueryEntry, { kind: "members" }> =>
        entry.kind === "members" && entry.spaceId === space,
    );
    const owner = members?.members.find((member) => member.isOwner);
    return (
      (owner?.displayName ?? (owner === undefined ? undefined : contacts().names.get(owner.accountId))) ??
      ""
    );
  }

  function readOwnershipOffers(
    entry: Extract<ScopedQueryEntry, { kind: "roles" }>,
    entries: readonly ScopedQueryEntry[],
    now: number,
  ) {
    const offers = entry.offers.filter((offer) => offer.mine);
    const before = offersSeen.get(entry.spaceId);
    const change = diff.diffOwnershipOffers(
      before,
      offers,
      entry.spaceId,
      spaceName(entry.spaceId),
      ownerName(entry.spaceId, entries),
      now,
    );
    // The first read states what is already open without a toast or a sound.
    for (const event of change.events) emit(event, before === undefined);
    for (const id of change.resolved) resolvedOffers.add(id);
    offersSeen.set(entry.spaceId, new Set(offers.map((offer) => offer.offerId)));
  }

  function readVoiceParticipants(
    entry: Extract<ScopedQueryEntry, { kind: "voiceParticipants" }>,
    now: number,
  ) {
    const { names, friends } = contacts();
    if (!allowed("voiceActivity") || !diff.changedSource(changed, entry.participants)) return;

    const key = `${entry.spaceId}/${entry.channelId}`;
    const peers = entry.participants
      .filter((peer) => !peer.blocked && peer.accountId !== accountId)
      .map((peer) => ({
        id: `${peer.accountId}:${peer.deviceId}:${peer.sinceMs}`,
        peer: peer.accountId,
      }));
    for (const event of diff.diffPresence(
      voiceSeen.get(key) ?? null,
      peers,
      friends,
      names,
      "voiceActivity",
      `/spaces/${entry.spaceId}/channels/${entry.channelId}`,
      now,
    ))
      emit(event);
    voiceSeen.set(key, new Set(peers.map((peer) => peer.id)));
  }

  function readJoinRequests(
    entry: Extract<ScopedQueryEntry, { kind: "joinRequests" }>,
    now: number,
  ) {
    const { names } = contacts();
    joinsFacts[entry.spaceId] = entry.requests.map(
      (row) => `${row.requesterAccountId}:${row.requestedAtMs}`,
    );
    for (const event of diff.diffJoinRequests(
      entry.requests,
      entry.spaceId,
      spaceName(entry.spaceId),
      names,
      now,
    )) {
      emit(event, event.source.type === "join" && event.source.requestedAt < startedAt);
    }
  }

  function queueMentionBackfill(
    unresolved: ReadonlySet<string>,
    entries: readonly ScopedQueryEntry[],
  ) {
    const pass = backfillPlan.pass(
      backfillChannels(entries, unresolved, (key) => channelLookState(accountId, key)),
    );
    backfill.add(pass.backfill);
    if (backfillPlan.deferred) schedule();
    for (const key of pass.markers) {
      if (pass.backfill.includes(key)) continue;
      const [space, channel] = key.split("/");
      void marker(space, channel).catch(() => {});
    }
  }

  function readSpaceSources(now: number): Set<string> | undefined {
    const query = scopedSpaceQueryStore.getState();
    const readable = readableInboxSpaceSources(query, accountId);
    pruneInboxSpaceBaselines(readable, baselines, changed);
    const { entries, canReadSpace } = readable;
    let joinedSpaces: Set<string> | undefined;
    if (query.accountId === accountId) {
      const list = query.entries[SCOPED_SPACE_LIST_KEY];
      if (list?.kind === "spaceList" && list.status === "ready") {
        joinedSpaces = new Set(
          list.spaces.filter((space) => space.isMember).map((space) => space.spaceId),
        );
        if (beforeSpaces !== list.spaces) {
          for (const event of diff.diffSpaceAccess(beforeSpaces, list.spaces, now)) {
            if (!suppressedInboxEvent(event, accountId)) emit(event);
          }
          beforeSpaces = list.spaces;
        }
      }
      for (const entry of entries) {
        if (entry.status !== "ready" || !diff.changedSource(changed, entry)) continue;
        switch (entry.kind) {
          case "messages":
            readChannelMessages(entry);
            break;
          case "members":
            readMemberRoles(entry, now);
            break;
          case "roles":
            readOwnershipOffers(entry, entries, now);
            break;
          case "voiceParticipants":
            readVoiceParticipants(entry, now);
            break;
          case "joinRequests":
            readJoinRequests(entry, now);
            break;
        }
      }
    }
    if (query.accountId !== accountId) return joinedSpaces;
    const unresolved = new Set(
      inboxStore
        .getState()
        .document.items.flatMap((item) =>
          !item.outcome && item.source.type === "channel" && canReadSpace(item.source.space)
            ? [`${item.source.space}/${item.source.channel}`]
            : [],
        ),
    );
    queueMentionBackfill(unresolved, entries);
    refreshReadMarkers(unresolved);
    return joinedSpaces;
  }
  return {
    read: (now: number) => ({
      joinedSpaces: readSpaceSources(now),
      channelCursors: cursors,
      resolvedStatuses: resolvedOffers,
    }),
    reset: () => backfillPlan.reset(),
    invalidateReadMarkers,
    // The owner clears `active()` first; closing the queue drops the catch-ups that wait.
    stop: () => backfill.setOpen(false),
  };
}
