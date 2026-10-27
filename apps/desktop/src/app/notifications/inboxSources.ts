import { foreignReactionIncreases } from "./reactionChanges";
import type { ScopedReaction } from "../../bridge/scopedMessageDto";
import { screenShareStore } from "../../features/screenShare/screenShareStore";
import type { ContactSnapshot, DeviceSnapshot } from "../../bridge/backend";
import { listenForInvalidations } from "../../bridge/stateEvents";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { conversationStore } from "../../features/messages/conversationStore";
import { dmCallLogStore } from "../../features/messages/calls/dmCallLogStore";
import { dmCallStore } from "../../features/messages/calls/dmCallStore";
import { dmCallEndNotice } from "../../features/messages/calls/dmCallModel";
import { scopedJoinsStore } from "../../features/scopedSpaces/scopedJoins";
import { fetchScopedJoinRequests } from "../../features/scopedSpaces/scopedSpaceQueries";
import { scopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { SCOPED_SPACE_LIST_KEY } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import { updateStore } from "../../features/updates/updateStore";
import { backupBuddyStore, refreshBackupBuddies } from "../../features/backup/backupBuddyStore";
import { backupIsStale } from "../../features/backup/backupBuddyModel";
import { publishInboxEvent } from "./inboxPublisher";
import { inboxStore, rememberInboxObservation, resolveInbox, setBuddyNudge } from "./inboxStore";
import type { InboxEvent, InboxFacts } from "./inboxModel";
import type { InboxKind } from "./inboxRegistry";
import { inboxChangeSuppressed as suppressed } from "./inboxLocalChanges";

const quiet = { toast: false, sound: null } as const;
let requestSourceRefresh = () => {};
export function refreshInboxSources() { requestSourceRefresh(); }

/** Source snapshots own resolution; this owner never manufactures an unread fact. */
export function startInboxSources(accountId: string, view?: () => { pathname: string; attended: boolean }): () => void {
  let alive = true, scheduled = false;
  let beforeContacts: readonly ContactSnapshot[] | null = null;
  let beforeDevices: readonly DeviceSnapshot[] | null = null;
  let beforeSpaces: readonly ScopedSpaceSummary[] | null = null;
  let beforeBuddies: Map<string, boolean> | null = null;
  let lastSnapshot: object | null = null;
  let lastUpdate: string | null = null;
  let degraded = false;
  const fetchedJoins = new Map<string, number>();
  const channelMarks: Record<string, number> = {};
  const watchedCalls = new Set<string>();
  const voiceSeen = new Map<string, Set<string>>();
  const rolesSeen = new Map<string, string>();
  const reactions = new Map<string, readonly ScopedReaction[]>();
  const downloads = new Map<string, string>();
  function downloadNews(key: string, state: string, bytes: number, name: string, route: string) {
    const before = downloads.get(key); downloads.set(key, state);
    while (downloads.size > 1000) downloads.delete(downloads.keys().next().value!);
    if (bytes < 10 * 1024 * 1024 || !before || !["waiting", "pending", "downloading"].includes(before)) return;
    if (state === "available") status("downloadComplete", `download:${key}:done`, "", name, route);
    else if (state === "failed" || state === "invalid") status("downloadFailed", `download:${key}:failed`, "", name, route);
  }
  function reactionNews(key: string, after: readonly ScopedReaction[], route: string, context: string) {
    const increases = foreignReactionIncreases(reactions.get(key), after);
    reactions.set(key, after);
    while (reactions.size > 1000) reactions.delete(reactions.keys().next().value!);
    for (const emoji of increases) status("reaction", `reaction:${key}:${emoji}:${after.find(row => row.emoji === emoji)?.count}`, "", `${context} ${emoji}`.trim(), route);
  }
  let sharesSeen: Set<string> | null = null;
  const startedAt = Date.now();
  // A bounded local baseline catches account security changes while this device was closed.
  const saved = inboxStore.getState().document.ext;
  if (Array.isArray(saved.observedDevices)) beforeDevices = saved.observedDevices.slice(0, 500).filter((entry): entry is DeviceSnapshot =>
    typeof entry === "object" && entry !== null && typeof entry.deviceId === "string" && Number.isSafeInteger(entry.deviceGeneration) && typeof entry.isLocal === "boolean"
    && (entry.name === null || typeof entry.name === "string") && (entry.platform === null || typeof entry.platform === "string")
    && ["active", "pending", "revoked", "conflict", "inactive"].includes(entry.status));
  const oldRequests = Array.isArray(saved.outgoingRequests) ? saved.outgoingRequests.slice(0, 500).filter((entry): entry is { peer: string; requestId: string } => typeof entry === "object" && entry !== null && typeof entry.peer === "string" && typeof entry.requestId === "string") : [];
  const emit = (event: InboxEvent, initial = false) => { if (alive) publishInboxEvent(accountId, event, initial ? quiet : undefined); };
  const status = (kind: InboxKind, key: string, actor: string, context: string, route: string, initial = false) =>
    emit({ id: key, kind, at: Date.now(), actor, context, source: { type: "status", key, route }, ext: {} }, initial);
  function read() {
    scheduled = false;
    if (!alive || !inboxStore.getState().ready || inboxStore.getState().accountId !== accountId) return;
    const load = canonicalStore.getState().loadState;
    if (load.kind !== "ready" || load.snapshot.account.state !== "ready" || load.snapshot.account.accountId !== accountId) return;
    const snapshot = load.snapshot, account = snapshot.account;
    if (account.state !== "ready") return;
    const names = new Map(account.contacts.map(contact => [contact.accountId, contact.profile?.displayName ?? contact.accountId.slice(0, 12)]));
    const facts: InboxFacts = { contacts: Object.fromEntries(account.contacts.map(contact => [contact.accountId, contact])), joins: {}, channelRead: {}, directRead: {}, returnedCalls: {}, resolvedStatuses: new Set() };
    if (beforeContacts !== account.contacts) {
      if (beforeContacts === null) for (const previous of oldRequests) {
        const contact = account.contacts.find(entry => entry.accountId === previous.peer);
        if (contact?.state === "accepted") status("friendAccepted", `friend-accepted:${contact.accountId}:${contact.requestId ?? previous.requestId}`, names.get(contact.accountId) ?? "", "", "/people");
      }
      for (const contact of account.contacts) {
        if (contact.state !== "pending" || !contact.canAccept || !contact.requestId) continue;
        emit({ id: `friend:${contact.accountId}:${contact.requestId}`, kind: "friendRequest", at: Date.now(), actor: names.get(contact.accountId)!, context: "",
          source: { type: "friend", peer: contact.accountId, requestId: contact.requestId }, ext: {} }, beforeContacts === null);
      }
      const friends = account.contacts.filter(contact => contact.state === "accepted");
      const document = inboxStore.getState().document;
      if (!document.firstFriendSeen && friends.length && beforeContacts !== null && !beforeContacts.some(contact => contact.state === "accepted")) setBuddyNudge(false);
      else if (!document.firstFriendSeen && friends.length) setBuddyNudge(true);
      beforeContacts = account.contacts;
      rememberInboxObservation("outgoingRequests", account.contacts.filter(contact => contact.state === "pending" && !contact.canAccept && contact.requestId).slice(0, 500).map(contact => ({ peer: contact.accountId, requestId: contact.requestId, ext: {} })));
    }
    if (beforeDevices !== account.devices.items) {
      if (beforeDevices) for (const device of account.devices.items) {
        if (device.isLocal) continue;
        const before = beforeDevices.find(entry => entry.deviceId === device.deviceId && entry.deviceGeneration === device.deviceGeneration);
        const key = `${device.deviceId}:${device.deviceGeneration}`;
        if (!before && device.status === "active" && !suppressed(`deviceAdded:${key}`)) status("deviceAdded", `device-added:${key}`, "", device.name ?? device.platform ?? "", "/devices");
        if (before && before.status !== "revoked" && device.status === "revoked" && !suppressed(`deviceRemoved:${key}`)) status("deviceRemoved", `device-removed:${key}`, "", device.name ?? device.platform ?? "", "/devices");
      }
      if (beforeDevices) for (const previous of beforeDevices) {
        const key = `${previous.deviceId}:${previous.deviceGeneration}`;
        if (!previous.isLocal && previous.status === "active" && !account.devices.items.some(device => device.deviceId === previous.deviceId && device.deviceGeneration === previous.deviceGeneration)
          && !suppressed(`deviceRemoved:${key}`)) status("deviceRemoved", `device-removed:${key}`, "", previous.name ?? previous.platform ?? "", "/devices");
      }
      beforeDevices = account.devices.items;
      rememberInboxObservation("observedDevices", account.devices.items.slice(0, 500).map(device => ({ ...device, ext: {} })));
    }
    if (lastSnapshot !== snapshot) {
      const nowDegraded = snapshot.backend.mailbox.state === "degraded";
      if (nowDegraded && !degraded) status("deliveryDegraded", `delivery-degraded:${Math.floor(Date.now() / 86400_000)}`, "", "", "/settings/mailbox", lastSnapshot === null);
      degraded = nowDegraded; lastSnapshot = snapshot;
    }
    if (!degraded) facts.resolvedStatuses = new Set(inboxStore.getState().document.items.filter(item => item.kind === "deliveryDegraded" && item.source.type === "status").map(item => item.source.type === "status" ? item.source.key : ""));
    const query = scopedSpaceQueryStore.getState();
    if (query.accountId === accountId) {
      const list = query.entries[SCOPED_SPACE_LIST_KEY];
      if (list?.kind === "spaceList" && list.status === "ready") {
        facts.joinedSpaces = new Set(list.spaces.filter(space => space.isMember).map(space => space.spaceId));
        if (beforeSpaces !== list.spaces) {
          if (beforeSpaces) for (const previous of beforeSpaces) {
            const next = list.spaces.find(space => space.spaceId === previous.spaceId);
            if (!suppressed(`spaceRemoved:${previous.spaceId}`) && previous.isMember && (!next || !next.isMember)) status("spaceRemoved", `space-removed:${previous.spaceId}:${Date.now()}`, "", previous.name, "/spaces");
            else if (next && !suppressed(`roleChanged:${next.spaceId}:${accountId}`) && !suppressed(`ownershipTransferred:${next.spaceId}`) && !suppressed(`permissionsEdited:${next.spaceId}`) && (previous.isOwner !== next.isOwner || previous.isAdmin !== next.isAdmin || previous.permissions.join() !== next.permissions.join())) status("roleChanged", `role:${next.spaceId}:${next.isOwner}:${next.isAdmin}:${next.permissions.join()}`, "", next.name, `/spaces/${next.spaceId}`);
          }
          beforeSpaces = list.spaces;
        }
      }
      for (const entry of Object.values(query.entries)) {
        if (entry.status !== "ready") continue;
        if (entry.kind === "messages") for (const message of entry.messages) if (message.authorAccountId === accountId) reactionNews(`channel:${entry.spaceId}:${message.createOperationId}`, message.reactions, `/spaces/${entry.spaceId}/channels/${entry.channelId}`, "");
        if (entry.kind === "messages") for (const message of entry.messages) if (message.authorAccountId !== accountId && message.content.kind === "available") for (const file of message.content.attachments) downloadNews(file.originOperationId, file.state, file.plaintextBytes, file.fileName, `/spaces/${entry.spaceId}/channels/${entry.channelId}`);
        if (entry.kind === "members") {
          const own = entry.members.find(member => member.accountId === accountId);
          if (own) {
            const key = `${own.isOwner}:${own.isAdmin}:${own.roleIds.join()}`;
            if (rolesSeen.has(entry.spaceId) && rolesSeen.get(entry.spaceId) !== key && !suppressed(`roleChanged:${entry.spaceId}:${accountId}`) && !suppressed(`permissionsEdited:${entry.spaceId}`)) status("roleChanged", `roles:${entry.spaceId}:${key}`, "", list?.kind === "spaceList" ? list.spaces.find(space => space.spaceId === entry.spaceId)?.name ?? "" : "", `/spaces/${entry.spaceId}`);
            rolesSeen.set(entry.spaceId, key);
          }
        }
        if (entry.kind === "voiceParticipants") {
          const key = `${entry.spaceId}/${entry.channelId}`;
          const before = voiceSeen.get(key);
          const ids = new Set(entry.participants.map(peer => `${peer.accountId}:${peer.deviceId}:${peer.sinceMs}`));
          for (const peer of entry.participants) {
            const id = `${peer.accountId}:${peer.deviceId}:${peer.sinceMs}`;
            if (before && !before.has(id) && peer.accountId !== accountId && !peer.blocked && account.contacts.some(contact => contact.accountId === peer.accountId && contact.state === "accepted")) status("voiceActivity", `voice:${key}:${id}`, names.get(peer.accountId) ?? peer.displayName ?? "", list?.kind === "spaceList" ? list.spaces.find(space => space.spaceId === entry.spaceId)?.name ?? "" : "", `/spaces/${entry.spaceId}/channels/${entry.channelId}`);
          }
          voiceSeen.set(key, ids);
        }
        if (entry.kind === "joinRequests") {
          facts.joins = { ...facts.joins, [entry.spaceId]: entry.requests.map(request => `${request.requesterAccountId}:${request.requestedAtMs}`) };
          for (const request of entry.requests) emit({ id: `join:${entry.spaceId}:${request.requesterAccountId}:${request.requestedAtMs}`, kind: "joinRequest", at: request.requestedAtMs,
            actor: request.displayName ?? names.get(request.requesterAccountId) ?? request.requesterAccountId.slice(0, 12), context: list?.kind === "spaceList" ? list.spaces.find(space => space.spaceId === entry.spaceId)?.name ?? "" : "",
            source: { type: "join", space: entry.spaceId, peer: request.requesterAccountId, requestedAt: request.requestedAtMs }, ext: {} }, request.requestedAtMs < startedAt);
        }

      }
    }
    const joins = scopedJoinsStore.getState();
    if (joins.accountId === accountId && joins.read) {
      facts.ownJoins = Object.fromEntries(joins.read.pending.map(join => [join.spaceId, { requestedAt: join.requestedAtMs, status: join.status }]));
      const queue = joins.read.counts.filter(entry => (fetchedJoins.get(entry.spaceId) ?? -1) !== entry.count);
      for (const entry of queue) {
        fetchedJoins.set(entry.spaceId, entry.count);
        void fetchScopedJoinRequests(scopedSpaceQueryStore, entry.spaceId).catch(() => { fetchedJoins.delete(entry.spaceId); });
      }
      // Zero counts and lost admin authority also resolve stale individual requests.
      for (const item of inboxStore.getState().document.items) if (item.source.type === "join") {
        const space = item.source.space;
        if (!joins.read.counts.some(entry => entry.spaceId === space && entry.count > 0)) facts.joins = { ...facts.joins, [space]: [] };
      }
    }
    const backup = backupBuddyStore.getState();
    if (backup.accountId === accountId && backup.status) {
      facts.buddies = Object.fromEntries(backup.status.buddies.map(buddy => [buddy.accountId, buddy]));
      const stale = backupIsStale(backup.status, Date.now()); facts.verifiedBackup = backup.status.enabled && !stale && backup.status.buddies.some(buddy => buddy.trusted && buddy.trustsBack && buddy.verifiedAtMs !== null);
      if (!backup.status.enabled || !backup.status.buddies.some(buddy => buddy.trusted)) facts.resolvedStatuses = new Set([...(facts.resolvedStatuses ?? []), ...inboxStore.getState().document.items.filter(item => item.kind === "backupStale" && item.source.type === "status").map(item => item.source.type === "status" ? item.source.key : "")]);
      for (const buddy of backup.status.buddies) if (buddy.trustsBack && !buddy.trusted) emit({ id: `buddy:${buddy.accountId}:${beforeBuddies?.get(buddy.accountId) === false ? Date.now() : "pick"}`, kind: "buddyPicked", at: Date.now(), actor: names.get(buddy.accountId) ?? buddy.accountId.slice(0, 12), context: "",
        source: { type: "buddy", peer: buddy.accountId }, ext: {} }, beforeBuddies === null);
      beforeBuddies = new Map(backup.status.buddies.map(buddy => [buddy.accountId, buddy.trustsBack]));
      if (stale) status("backupStale", `backup-stale:${Math.max(0, ...backup.status.buddies.map(buddy => buddy.verifiedAtMs ?? 0))}`, "", "", "/settings/privacy", true);
    }
    const conversations = conversationStore.getState();
    if (conversations.accountId === accountId) for (const entry of Object.values(conversations.entries)) {
      const peer = entry.messages[0]?.peerAccountId;
      if (peer) for (const message of entry.messages) if (message.direction === "outgoing") reactionNews(`direct:${peer}:${message.deliveryId}`, message.reactions ?? [], `/messages/classic/${peer}`, "");
      if (peer) for (const message of entry.messages) if (message.direction === "incoming") for (const file of message.attachments) downloadNews(file.contentId, file.state, file.plaintextBytes, file.fileName, `/messages/classic/${peer}`);
      if (peer) facts.directRead = { ...facts.directRead, [peer]: { sequence: entry.readThroughSeq, createdAt: entry.readThroughCreatedAtMs } };
    }
    const calls = dmCallLogStore.getState();
    if (calls.accountId === accountId) for (const [peer, entries] of Object.entries(calls.peers)) for (const call of entries) {
      if (call.direction === "outgoing") facts.returnedCalls = { ...facts.returnedCalls, [peer]: Math.max(facts.returnedCalls?.[peer] ?? 0, call.startedAtMs) };
      if (dmCallEndNotice(call) === "missed" && !watchedCalls.has(call.callId)) {
        watchedCalls.add(call.callId); emit({ id: `missed:${call.callId}`, kind: "missedCall", at: call.endedAtMs, actor: names.get(peer) ?? peer.slice(0, 12), context: "", source: { type: "call", peer, callId: call.callId, endedAt: call.endedAtMs }, ext: {} }, true);
      }
    }
    const call = dmCallStore.getState().state.call;
    if (dmCallStore.getState().accountId === accountId && call?.direction === "outgoing") facts.returnedCalls = { ...facts.returnedCalls, [call.peerAccountId]: call.startedAtMs };
    const shares = screenShareStore.getState().state.streams;
    const nextShares = new Set(shares.map(stream => `${stream.sharer.accountId}:${stream.info.generation}`));
    for (const stream of shares) if (sharesSeen && !sharesSeen.has(`${stream.sharer.accountId}:${stream.info.generation}`) && stream.info.source === "screen" && stream.sharer.accountId !== accountId && account.contacts.some(contact => contact.accountId === stream.sharer.accountId && contact.state === "accepted")) status("screenShare", `share:${stream.sharer.accountId}:${stream.info.generation}`, names.get(stream.sharer.accountId) ?? "", "", `/messages/classic/${stream.sharer.accountId}`);
    sharesSeen = nextShares;
    const release = updateStore.getState().release;
    if (release && lastUpdate !== release.version) { lastUpdate = release.version; status("updateAvailable", `update:${release.version}`, "", release.version, "/settings/about"); }
    const savedMarks = inboxStore.getState().document.ext.channelReadMarks;
    if (typeof savedMarks === "object" && savedMarks !== null && !Array.isArray(savedMarks)) for (const [key, value] of Object.entries(savedMarks)) {
      if (typeof value === "number" && Number.isSafeInteger(value) && value >= 0) channelMarks[key] = value;
    }
    facts.channelRead = channelMarks;
    const currentView = view?.();
    if (currentView?.attended) {
      facts.viewedSpace = /^\/spaces\/([a-f0-9]{64})(?:\/|$)/.exec(currentView.pathname)?.[1] ?? null;
      facts.viewedSpaceList = currentView.pathname === "/spaces";
      const viewable = new Set<InboxKind>(["friendAccepted", "joinApproved", "joinDeclined", "deviceAdded", "deviceRemoved", "accountRestored", "downloadComplete", "downloadFailed", "updateAvailable"]);
      facts.viewedStatuses = new Set(inboxStore.getState().document.items.filter(item => viewable.has(item.kind) && item.source.type === "status"
        && (currentView.pathname === item.source.route || currentView.pathname.startsWith(`${item.source.route}/`))).map(item => item.source.type === "status" ? item.source.key : ""));
    }
    resolveInbox(facts);
  }
  const schedule = () => { if (!scheduled && alive) { scheduled = true; queueMicrotask(read); } };
  const subscriptions = [canonicalStore.subscribe(schedule), scopedSpaceQueryStore.subscribe(schedule), scopedJoinsStore.subscribe(schedule), backupBuddyStore.subscribe(schedule), conversationStore.subscribe(schedule), dmCallLogStore.subscribe(schedule), dmCallStore.subscribe(schedule), updateStore.subscribe(schedule), screenShareStore.subscribe(schedule), inboxStore.subscribe(schedule)];
  let unlisten: (() => void) | null = null;
  void listenForInvalidations(event => {
    if (!alive || (event.accountId !== null && event.accountId !== accountId)) return;
    if (event.full) fetchedJoins.clear();
    if (event.full || event.scopes.some(scope => scope.kind === "account")) void refreshBackupBuddies().catch(() => {});
    for (const scope of event.scopes) if (scope.kind === "space") fetchedJoins.delete(scope.spaceId);
    schedule();
  }).then(stop => { if (alive) unlisten = stop; else stop(); }, () => {});
  const refresh = () => {
    for (const entry of Object.values(scopedSpaceQueryStore.getState().entries)) if (entry.kind === "joinRequests" && entry.status === "error") fetchedJoins.delete(entry.spaceId);
    void refreshBackupBuddies().catch(() => {}); schedule();
  };
  requestSourceRefresh = schedule;
  const timer = window.setInterval(refresh, 60_000);
  window.addEventListener("focus", refresh); refresh();
  return () => { alive = false; if (requestSourceRefresh === schedule) requestSourceRefresh = () => {}; unlisten?.(); subscriptions.forEach(stop => stop()); window.clearInterval(timer); window.removeEventListener("focus", refresh); };
}
