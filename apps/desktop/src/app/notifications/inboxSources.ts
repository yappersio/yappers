import { groupDataSnapshot } from "../../features/groups/groupData";
import { readChatPreferences } from "../../features/groups/chatPreferences";
import { groupNotificationsSilent } from "./groupNotificationPolicy";
import { MentionBackfillPlan, type BackfillChannel } from "./mentionBackfillPlan";
import { channelLookState, channelLookVersion, followChannelLooks } from "./channelLookActivity";
import { diffBuddyPicks, parseBuddyObservations } from "./buddyPickDiff";
import type { ScopedReaction } from "../../bridge/scopedMessageDto";
import { screenShareStore } from "../../features/screenShare/screenShareStore";
import type { AppSnapshot, ContactSnapshot, DeviceSnapshot } from "../../bridge/backend";
import { listenForInvalidations } from "../../bridge/stateEvents";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { conversationStore } from "../../features/messages/conversationStore";
import { dmCallLogStore } from "../../features/messages/calls/dmCallLogStore";
import { dmCallStore } from "../../features/messages/calls/dmCallStore";
import { scopedJoinsStore } from "../../features/scopedSpaces/scopedJoins";
import { fetchScopedJoinRequests } from "../../features/scopedSpaces/scopedSpaceQueries";
import {
  type ScopedQueryEntry,
  scopedSpaceQueryStore,
} from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { SCOPED_SPACE_LIST_KEY } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import { updateStore } from "../../features/updates/updateStore";
import { backupBuddyStore, refreshBackupBuddies } from "../../features/backup/backupBuddyStore";
import { backupIsStale } from "../../features/backup/backupBuddyModel";
import { publishInboxEvent } from "./inboxPublisher";
import { inboxStore, rememberInboxObservation, resolveInbox, setBuddyNudge } from "./inboxStore";
import type { InboxEvent, InboxFacts } from "./inboxModel";
import type { InboxKind } from "./inboxRegistry";
import { inboxChangeSuppressed as suppressed } from "../../state/inboxLocalChanges";

import * as diff from "./inboxSourceDiffs";
import { scopedChannelMessages, scopedChannelReadMarker } from "../../bridge/scopedMessagesBridge";
import { CatchUpQueue } from "../../features/messages/catchUpQueue";
import { backfillMentions } from "./mentionBackfill";
import {
  isChannelMuted,
  isSpaceMuted,
  notificationPreferencesStore,
} from "./notificationPreferences";
import { notificationLevelsStore, spaceNotificationLevel } from "./notificationLevels";
import { inboxKindEnabled } from "./inboxRegistry";
import { inboxPreferencesStore } from "./inboxPreferences";
import { scopedBlockedAuthors } from "../../features/scopedSpaces/scopedTimelineAdapter";
type ReadyAccount = Extract<AppSnapshot["account"], { state: "ready" }>;
const quiet = { toast: false, sound: null } as const;
let requestSourceRefresh = () => {};
export function refreshInboxSources() {
  requestSourceRefresh();
}

/** I/O owner only. Source transitions live in tested pure diffs. */
export function startInboxSources(
  accountId: string,
  view?: () => { pathname: string; attended: boolean },
  startedAt = Date.now(),
): () => void {
  let alive = true;
  let scheduled: ReturnType<typeof setTimeout> | null = null;
  const changed = new WeakSet<object>();
  let beforeContacts: readonly ContactSnapshot[] | null = null;
  const saved = inboxStore.getState().document.ext;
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
  let beforeSpaces: readonly ScopedSpaceSummary[] | null = null;
  let beforeBuddies = parseBuddyObservations(saved.buddyEpisodes);
  let staleBefore: boolean | undefined;
  let lastUpdate: string | null = null;
  let degraded = false;
  let firstSnapshot = true;
  let names = new Map<string, string>();
  let friends = new Set<string>();
  let contactFacts: InboxFacts["contacts"] = {};
  let backupFacts: InboxFacts = {};
  const joinsFacts: Record<string, string[]> = {};
  const directRead: Record<string, { sequence: string | null; createdAt: number | null }> = {};
  const returnedCalls: Record<string, number> = {};
  const cursors: Record<string, string | null> = {};
  const markerFlights = new Map<string, Promise<string | null>>();
  const fetchedJoins = new Map<string, number>();
  const watchedCalls = new Set<string>();
  const voiceSeen = new Map<string, Set<string>>();
  const rolesSeen = new Map<string, string>();
  const ownNames = new Map<string, string>();
  const reactions = new Map<string, readonly ScopedReaction[]>();
  const downloads = new Map<string, string>();
  let sharesSeen: Set<string> | null = null;
  const backfillPlan = new MentionBackfillPlan(channelLookVersion());
  const emit = (event: InboxEvent, initial = false) => {
    if (alive) publishInboxEvent(accountId, event, initial ? quiet : undefined);
  };
  const allowed = (kind: InboxKind) =>
    inboxKindEnabled(kind, inboxPreferencesStore.getState().preferences);
  const spaceName = (space: string) => {
    const list = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
    return list?.kind === "spaceList"
      ? (list.spaces.find((row) => row.spaceId === space)?.name ?? "")
      : "";
  };
  function schedule() {
    if (scheduled === null && alive) scheduled = setTimeout(read, 250);
  }
  function marker(space: string, channel: string): Promise<string | null> {
    const key = `${space}/${channel}`;
    const held = markerFlights.get(key);
    if (held) return held;
    const flight = scopedChannelReadMarker(space, channel)
      .then((cursor) => {
        if (alive && inboxStore.getState().accountId === accountId) {
          cursors[key] = cursor;
          resolveInbox({ channelCursors: { [key]: cursor } });
        }
        return cursor;
      })
      .finally(() => markerFlights.delete(key));
    markerFlights.set(key, flight);
    return flight;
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
      if (
        !alive ||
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
      if (!alive) return;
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
  function reactionNews(key: string, after: readonly ScopedReaction[], route: string) {
    if (!allowed("reaction")) return;
    for (const event of diff.diffReactions(reactions.get(key), after, key, route, Date.now()))
      emit(event);
    reactions.set(key, after);
    if (reactions.size > 1000) reactions.delete(reactions.keys().next().value!);
  }
  function downloadNews(key: string, state: string, bytes: number, route: string) {
    if (!allowed("downloadComplete")) return;
    for (const event of diff.diffDownload(
      downloads.get(key),
      state,
      bytes,
      key,
      route,
      Date.now(),
    )) {
      emit(event);
    }
    downloads.set(key, state);
    if (downloads.size > 1000) downloads.delete(downloads.keys().next().value!);
  }
  function suppressedEvent(event: InboxEvent): boolean {
    if (event.kind === "deviceAdded" || event.kind === "deviceRemoved") return suppressed(event.id);
    const route = event.source.type === "status" ? event.source.route : "";
    const space = route.split("/")[2] ?? event.id.split(":")[1];
    return event.kind === "spaceRemoved"
      ? suppressed(`spaceRemoved:${event.id.split(":")[1]}`)
      : event.kind === "roleChanged" &&
          (suppressed(`roleChanged:${space}:${accountId}`) ||
            suppressed(`permissionsEdited:${space}`) ||
            suppressed(`ownershipTransferred:${space}`));
  }
  function readContactSource(account: ReadyAccount, now: number) {
    const inbox = inboxStore.getState();
    if (beforeContacts !== account.contacts) {
      names = new Map(
        account.contacts.map((contact) => [contact.accountId, contact.profile?.displayName ?? ""]),
      );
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

  function readDeviceSource(account: ReadyAccount, now: number) {
    if (beforeDevices !== account.devices.items) {
      for (const event of diff.diffDevices(beforeDevices, account.devices.items, now)) {
        if (!suppressedEvent(event)) emit(event);
      }
      beforeDevices = account.devices.items;
      rememberInboxObservation("observedDevices", account.devices.items.slice(0, 500));
    }
  }

  function readNetworkSource(snapshot: AppSnapshot, now: number) {
    if (diff.changedSource(changed, snapshot)) {
      const next = snapshot.backend.mailbox.state === "degraded";
      for (const event of diff.diffDegraded(degraded, next, now)) emit(event, firstSnapshot);
      degraded = next;
      firstSnapshot = false;
    }
  }

  function readChannelMessages(
    entry: Extract<ScopedQueryEntry, { kind: "messages" }>,
    now: number,
  ) {
    if (!diff.changedSource(changed, entry.messages)) return;

    const route = `/spaces/${entry.spaceId}/channels/${entry.channelId}`;
    for (const message of entry.messages) {
      if (message.authorAccountId === accountId) {
        reactionNews(
          `channel:${entry.spaceId}:${message.createOperationId}`,
          message.reactions,
          route,
        );
      } else if (message.content.kind === "available") {
        for (const file of message.content.attachments) {
          downloadNews(file.originOperationId, file.state, file.plaintextBytes, route);
        }
      }
    }
  }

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
        if (!suppressedEvent(event)) emit(event);
      }
      rolesSeen.set(entry.spaceId, key);
    }
  }

  function readVoiceParticipants(
    entry: Extract<ScopedQueryEntry, { kind: "voiceParticipants" }>,
    now: number,
  ) {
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

  function queueMentionBackfill() {
    const inbox = inboxStore.getState();
    const query = scopedSpaceQueryStore.getState();
    const channelsForPass: BackfillChannel[] = [];
    for (const entry of Object.values(query.entries)) {
      if (entry.kind !== "channels" || entry.status !== "ready") continue;
      for (const channel of entry.channels) {
        if (channel.channelType !== "text") continue;
        const key = `${entry.spaceId}/${channel.channelId}`;
        const activity = channelLookState(accountId, key);
        channelsForPass.push({
          key,
          unread: channel.unreadCount,
          liveVersion: activity.version,
          pending: activity.pending > 0,
        });
      }
    }
    const pass = backfillPlan.pass(channelsForPass);
    backfill.add(pass.backfill);
    for (const key of pass.markers) {
      if (pass.backfill.includes(key)) continue;
      const [space, channel] = key.split("/");
      if (
        inbox.document.items.some(
          (item) =>
            !item.outcome &&
            item.source.type === "channel" &&
            item.source.space === space &&
            item.source.channel === channel,
        )
      ) {
        void marker(space, channel).catch(() => {});
      }
    }
  }

  function readSpaceSources(now: number): Set<string> | undefined {
    const query = scopedSpaceQueryStore.getState();
    let joinedSpaces: Set<string> | undefined;
    if (query.accountId === accountId) {
      const list = query.entries[SCOPED_SPACE_LIST_KEY];
      if (list?.kind === "spaceList" && list.status === "ready") {
        joinedSpaces = new Set(
          list.spaces.filter((space) => space.isMember).map((space) => space.spaceId),
        );
        if (beforeSpaces !== list.spaces) {
          for (const event of diff.diffSpaceAccess(beforeSpaces, list.spaces, now)) {
            if (!suppressedEvent(event)) emit(event);
          }
          beforeSpaces = list.spaces;
        }
      }
      for (const entry of Object.values(query.entries)) {
        if (entry.status !== "ready" || !diff.changedSource(changed, entry)) continue;
        switch (entry.kind) {
          case "messages":
            readChannelMessages(entry, now);
            break;
          case "members":
            readMemberRoles(entry, now);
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
    queueMentionBackfill();
    return joinedSpaces;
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
      const picks = diffBuddyPicks(beforeBuddies, backup.status.buddies, names, now);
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

  function readConversationSource() {
    const conversations = conversationStore.getState();
    if (conversations.accountId === accountId) {
      for (const [key, entry] of Object.entries(conversations.entries)) {
        if (!diff.changedSource(changed, entry)) continue;
        const peer = key.slice(accountId.length + 1);
        directRead[peer] = {
          sequence: entry.readThroughSeq,
          createdAt: entry.readThroughCreatedAtMs,
        };
        if (!diff.changedSource(changed, entry.messages)) continue;
        for (const message of entry.messages) {
          if (message.direction === "outgoing")
            reactionNews(
              `direct:${peer}:${message.deliveryId}`,
              message.reactions ?? [],
              `/messages/classic/${peer}`,
            );
          else
            for (const file of message.attachments) {
              downloadNews(
                file.contentId,
                file.state,
                file.plaintextBytes,
                `/messages/classic/${peer}`,
              );
            }
        }
      }
    }
  }

  function readCallSource(now: number) {
    const calls = dmCallLogStore.getState();
    if (calls.accountId === accountId)
      for (const [peer, entries] of Object.entries(calls.peers)) {
        if (!diff.changedSource(changed, entries)) continue;
        const result = diff.diffCallHistory(entries, watchedCalls, names.get(peer) ?? "", now);
        returnedCalls[peer] = Math.max(returnedCalls[peer] ?? 0, result.returnedAt);
        for (const event of result.events) {
          watchedCalls.add(event.id.slice(7));
          emit(event, true);
        }
      }
    const call = dmCallStore.getState().state.call;
    if (dmCallStore.getState().accountId === accountId && call?.direction === "outgoing") {
      returnedCalls[call.peerAccountId] = call.startedAtMs;
    }
  }

  function readShareSource(now: number) {
    const shares = screenShareStore.getState().state.streams;
    if (allowed("screenShare") && diff.changedSource(changed, shares)) {
      const peers = shares
        .filter(
          (stream) => stream.info.source === "screen" && stream.sharer.accountId !== accountId,
        )
        .map((stream) => ({
          id: `${stream.sharer.accountId}:${stream.info.generation}`,
          peer: stream.sharer.accountId,
        }));
      for (const event of diff.diffPresence(
        sharesSeen,
        peers,
        friends,
        names,
        "screenShare",
        "",
        now,
      )) {
        emit(event);
      }
      sharesSeen = new Set(peers.map((peer) => peer.id));
    }
  }

  function readReleaseSource(now: number) {
    const version = updateStore.getState().release?.version ?? null;
    for (const event of diff.diffRelease(lastUpdate, version, now)) emit(event);
    lastUpdate = version;
  }

  function reconcileSources(joinedSpaces: Set<string> | undefined) {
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
      directRead,
      returnedCalls,
      joinedSpaces,
      ...backupFacts,
      channelCursors: cursors,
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
      resolvedStatuses,
      viewedStatuses,
    });
  }

  function read() {
    scheduled = null;
    const inbox = inboxStore.getState();
    if (!alive || !inbox.ready || inbox.accountId !== accountId) return;
    const load = canonicalStore.getState().loadState;
    if (
      load.kind !== "ready" ||
      load.snapshot.account.state !== "ready" ||
      load.snapshot.account.accountId !== accountId
    )
      return;
    const snapshot = load.snapshot,
      account = snapshot.account;
    if (account.state !== "ready") return;
    const now = Date.now();
    readContactSource(account, now);
    readDeviceSource(account, now);
    readNetworkSource(snapshot, now);
    const joinedSpaces = readSpaceSources(now);
    readJoinSource();
    readBackupSource(now);
    readConversationSource();
    readCallSource(now);
    readShareSource(now);
    readReleaseSource(now);
    reconcileSources(joinedSpaces);
  }
  const subscriptions = [
    followChannelLooks(schedule),
    canonicalStore.subscribe(schedule),
    scopedSpaceQueryStore.subscribe(schedule),
    scopedJoinsStore.subscribe(schedule),
    backupBuddyStore.subscribe(schedule),
    conversationStore.subscribe(schedule),
    dmCallLogStore.subscribe(schedule),
    dmCallStore.subscribe(schedule),
    updateStore.subscribe(schedule),
    screenShareStore.subscribe(schedule),
    inboxStore.subscribe(schedule),
  ];
  let unlisten: (() => void) | null = null;
  void listenForInvalidations((event) => {
    if (!alive || (event.accountId !== null && event.accountId !== accountId)) return;
    if (event.full && event.fullCause !== "command") {
      fetchedJoins.clear();
      backfillPlan.reset();
    }
    if (event.full || event.scopes.some((scope) => scope.kind === "account")) {
      void refreshBackupBuddies().catch(() => {});
    }
    for (const scope of event.scopes)
      if (scope.kind === "space") fetchedJoins.delete(scope.spaceId);
    schedule();
  }).then(
    (stop) => {
      if (alive) unlisten = stop;
      else stop();
    },
    () => {},
  );
  const refresh = () => {
    void refreshBackupBuddies().catch(() => {});
    schedule();
  };
  requestSourceRefresh = schedule;
  const timer = window.setInterval(refresh, 60_000);
  window.addEventListener("focus", refresh);
  refresh();
  return () => {
    alive = false;
    if (scheduled !== null) clearTimeout(scheduled);
    backfill.setOpen(false);
    if (requestSourceRefresh === schedule) requestSourceRefresh = () => {};
    unlisten?.();
    subscriptions.forEach((stop) => stop());
    window.clearInterval(timer);
    window.removeEventListener("focus", refresh);
  };
}
