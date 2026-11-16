import { fetchScopedJoinRequests } from "../features/scopedSpaces/scopedSpaceQueries";
import { scopedSpaceQueryStore } from "../features/scopedSpaces/scopedSpaceQueryStore";
import { appLockStore } from "../features/lock/appLockStore";
import { updateInboxPreferences } from "../app/notifications/inboxPreferences";
import { invoke } from "@tauri-apps/api/core";
import { previewIds } from "../../e2e/preview/index.mjs";
import { inboxStore, persistInbox, setBuddyNudge } from "../app/notifications/inboxStore";
import { type InboxEvent, type InboxItem } from "../app/notifications/inboxModel";
import { openBackupBuddy, refreshBackupBuddies } from "../features/backup/backupBuddyStore";
import { openPersonProfile } from "../features/profile/PersonProfileModal";
import { canonicalStore } from "../state/canonical/canonicalStore";
import { callMessages } from "../i18n/callMessages";
import { scopedChannelMessages } from "../bridge/scopedMessagesBridge";
import { downloadKey, settleDownload, startDownload } from "../features/downloads/downloadsStore";

/** Explicit capture fixtures only. Production never imports this module. */
export async function seedInboxPreview(variant: string): Promise<void> {
  const deadline = performance.now() + 15_000;
  while (!inboxStore.getState().ready || inboxStore.getState().accountId !== previewIds.localAccountId) {
    if (performance.now() > deadline) throw new Error("Inbox fixture account did not become ready");
    await new Promise(resolve => window.setTimeout(resolve, 30));
  }
  if (variant === "dm-video-lock") {
    await invoke("app_password_set", { currentPassword: null, newPassword: "hub-preview" });
    await invoke("app_lock");
    return;
  }
  const load = canonicalStore.getState().loadState;
  if (variant === "ios-invites") { updateInboxPreferences({ category: "messages", enabled: false }); return; }
  if (load.kind !== "ready" || load.snapshot.account.state !== "ready") throw new Error("Inbox fixture has no account");
  const peer = load.snapshot.account.contacts.find(contact => contact.accountId === previewIds.account("aiko") && contact.state === "accepted")
    ?? load.snapshot.account.contacts.find(contact => contact.state === "accepted");
  const name = peer?.profile?.displayName ?? "Aiko Tanaka";
  const now = Date.now();
  if (peer) {
    const trusted = ["buddy-trusted", "buddy-mutual", "buddy-verified"].includes(variant);
    const trustsBack = variant !== "buddy-trusted";
    await invoke("preview_seed_backup", { enabled: variant !== "buddy-off" && variant !== "buddy-password", buddies: [{ accountId: peer.accountId, trusted, trustsBack, verifiedAtMs: variant === "buddy-verified" ? now - 90_000 : null, holdingBytes: trusted && trustsBack ? 48_213 : null }] });
    await refreshBackupBuddies();
  }
  if (variant === "buddy-password") {
    await invoke("app_password_set", { currentPassword: null, newPassword: "hub-preview" });
    while (!appLockStore.getState().status?.passwordSet) { if (performance.now() > deadline) throw new Error("Password fixture did not become ready"); await new Promise(resolve => window.setTimeout(resolve, 20)); }
  }
  if (variant.startsWith("buddy-")) { if (peer) openBackupBuddy(peer.accountId, name, document.querySelector<HTMLElement>("[data-inbox-bell]")); return; }
  if (variant === "profile-note") { if (peer) openPersonProfile(peer.accountId); return; }
  if (variant === "nudge") { setBuddyNudge(false); return; }
  if (variant === "empty") { inboxStore.setState({ document: { ...inboxStore.getState().document, items: [] } }); return; }
  if (variant === "layout") {
    await fetchScopedJoinRequests(scopedSpaceQueryStore, previewIds.space("tokyo"));
    await new Promise(resolve => window.setTimeout(resolve, 750));
  }
  const old = inboxStore.getState().document.items.filter(item => item.kind === "friendRequest" || item.kind === "joinRequest");
  // The fixture must not depend on the production adapter's 250 ms hydration schedule.
  if (peer) old.push({
    id: `buddy:${peer.accountId}:1`, kind: "buddyPicked", at: now - 10_000,
    actor: name, context: "", source: { type: "buddy", peer: peer.accountId }, ext: {},
    count: 1, receipts: [`buddy:${peer.accountId}:1`], acknowledgedAt: null, outcome: null,
  });
  const make = (event: InboxEvent, read = false): InboxItem => ({ ...event, count: 1, receipts: [event.id], acknowledgedAt: read ? now : null, outcome: null });
  if (variant === "history-share") {
    // #182: the friend's ask and the security row another device of ours would see. Both are
    // real catalogue kinds; this fixture only puts them in the bell without a live transfer.
    const range = callMessages().messages.historyShare.range30;
    inboxStore.setState({
      document: {
        ...inboxStore.getState().document,
        items: [
          make({
            id: "fixture:history-request",
            kind: "historyRequest",
            at: now - 60_000,
            actor: name,
            context: range,
            source: {
              type: "status",
              key: "fixture:history-request",
              route: `/messages/classic/${peer?.accountId ?? previewIds.account("aiko")}`,
            },
            ext: {},
          }),
          make({
            id: "fixture:history-elsewhere",
            kind: "historyRequestedElsewhere",
            at: now - 120_000,
            actor: name,
            context: "MacBook Air",
            source: { type: "status", key: "fixture:history-elsewhere", route: "/devices" },
            ext: {},
          }),
        ],
      },
    });
    persistInbox();
    return;
  }
  if (variant === "download") {
    const spaceId = previewIds.space("tokyo");
    const channelId = previewIds.channel("tokyo", "general");
    const page = await scopedChannelMessages(spaceId, channelId, null, 200);
    const message = page.messages.find((row) => row.content.kind === "available" &&
      row.content.attachments.some((attachment) => attachment.fileName === "shibuya-crossing.jpg"));
    const attachment = message?.content.kind === "available"
      ? message.content.attachments.find((row) => row.fileName === "shibuya-crossing.jpg") : undefined;
    if (message !== undefined && attachment !== undefined) {
      const file = { kind: "space" as const, spaceId, channelId,
        createOperationId: message.createOperationId, originOperationId: attachment.originOperationId };
      const sender = load.snapshot.account.contacts.find((contact) =>
        contact.accountId === message.authorAccountId)?.profile?.displayName ?? "";
      startDownload({
        accountId: previewIds.localAccountId, file, fileName: attachment.fileName,
        mediaType: attachment.mediaType, plaintextBytes: attachment.plaintextBytes,
        senderName: sender, received: message.authorAccountId !== previewIds.localAccountId,
        source: { kind: "space", spaceName: "Tokyo Crew", channelName: "general" }, listed: true,
      }, now - 60_000);
      settleDownload(downloadKey(previewIds.localAccountId, file), "done", now);
      const event: InboxEvent = {
        id: `download:${attachment.originOperationId}`, kind: "downloadComplete", at: now + 1_000,
        actor: "", context: attachment.fileName,
        source: { type: "status", key: `download:${attachment.originOperationId}`,
          route: `/spaces/${spaceId}/channels/${channelId}` },
        ext: {},
      };
      inboxStore.setState({ document: { ...inboxStore.getState().document, items: [make(event)] } });
      persistInbox(); return;
    }
  }
  const events: InboxEvent[] = [
    { id: "fixture:mention", kind: "mention", at: now - 20_000, actor: name, context: "#general · Tokyo Crew", source: { type: "channel", space: previewIds.space("tokyo"), channel: previewIds.channel("tokyo", "general"), message: "ab".repeat(32), createdAt: now }, ext: {} },
    { id: "fixture:missed", kind: "missedCall", at: now - 80_000, actor: name, context: "",
      source: { type: "call", video: false, peer: peer?.accountId ?? previewIds.account("aiko"),
      callId: "12".repeat(16), endedAt: now }, ext: {} },
    { id: "fixture:device", kind: "deviceAdded", at: now - 180_000, actor: "", context: "MacBook Air", source: { type: "status", key: "fixture:device", route: "/devices" }, ext: {} },
    { id: "fixture:file", kind: "downloadComplete", at: now - 2 * 86400_000, actor: "", context: "", source: { type: "status", key: "fixture:file", route: "/settings/contribution" }, ext: {} },
    { id: "fixture:update", kind: "updateAvailable", at: now - 3 * 86400_000, actor: "", context: "0.8.1", source: { type: "status", key: "fixture:update", route: "/settings/about" }, ext: {} },
    { id: "fixture:accepted", kind: "friendAccepted", at: now - 9 * 86400_000, actor: "Kenji Sato", context: "", source: { type: "status", key: "fixture:accepted", route: "/people" }, ext: {} },
  ];
  if (variant === "resolved") {
    const accepted: InboxItem = { ...make({ id: "fixture:resolved", kind: "friendRequest", at: now - 120_000, actor: name, context: "", source: { type: "friend", peer: peer?.accountId ?? previewIds.account("aiko"), requestId: "fixture:old-request" }, ext: {} }, true), outcome: "accepted" };
    inboxStore.setState({ document: { ...inboxStore.getState().document, items: [accepted, ...events.filter(event => event.kind === "downloadComplete" || event.kind === "updateAvailable").map(event => make(event, true))] } });
    persistInbox(); return;
  }
  if (variant === "layout") {
    const other = load.snapshot.account.contacts.find(contact => contact.state === "accepted" && contact.accountId !== peer?.accountId);
    if (peer && other) {
      await invoke("preview_seed_backup", { enabled: true, buddies: [
        { accountId: peer.accountId, trusted: false, trustsBack: true, verifiedAtMs: null, holdingBytes: null },
        { accountId: other.accountId, trusted: true, trustsBack: true, verifiedAtMs: now - 60 * 86400_000, holdingBytes: 48213 },
      ] });
      await refreshBackupBuddies();
      await new Promise(resolve => window.setTimeout(resolve, 750));
    }
    const longPeer = previewIds.account("notification-layout-person");
    const layout: InboxItem[] = [
      ...old.filter((item, index) => index === old.findIndex(other => other.kind === item.kind)),
      make(events[1]),
      make({ id: "fixture:recheck", kind: "backupStale", at: now - 90_000, actor: "", context: "", source: { type: "status", key: "fixture:recheck", route: "/settings/backup" }, ext: {} }),
      make({ id: "fixture:invite", kind: "spaceInvite", at: now - 100_000, actor: "Şule İrem Yılmaz Öztürk ve Tasarım Topluluğu", context: "İstanbul Tasarım Topluluğu", source: { type: "invite", space: null, peer: longPeer, sequence: "1", createdAt: now }, ext: {} }),
      make({ ...events[0], context: "Tokyo Crew · #general", ext: { actorId: peer?.accountId } }),
      {
        ...make({ ...events[0], id: "fixture:read-mention", at: now - 180_000,
          source: { type: "channel", space: previewIds.space("tokyo"),
            channel: previewIds.channel("tokyo", "general"), message: "cd".repeat(32),
            createdAt: now - 180_000 }, ext: { actorId: peer?.accountId } }, true),
        outcome: "read",
      },
      make({ ...events[2], at: now - 240_000 }, true),
      make({ ...events[5], at: now - 300_000, ext: { actorId: other?.accountId } }, true),
    ];
    inboxStore.setState({ document: { ...inboxStore.getState().document, items: layout } });
    persistInbox(); return;
  }
  if (variant === "dm-video") {
    const event: InboxEvent = {
      id: "fixture:missed-video", kind: "missedCall", at: now - 120_000,
      actor: name, context: "",
      source: { type: "call", peer: peer?.accountId ?? previewIds.account("aiko"),
        callId: "ab".repeat(16), endedAt: now - 120_000, video: true }, ext: {},
    };
    inboxStore.setState({ document: { ...inboxStore.getState().document, items: [make(event,
      false)] } });
    persistInbox(); return;
  }
  const history = variant === "long" ? Array.from({ length: 220 }, (_, i) => make({ ...events[2], id: `fixture:history:${i}`, at: now - (i + 1) * 120_000, context: `Device ${i + 1}` }, i % 2 === 0)) : [];
  inboxStore.setState({ document: { ...inboxStore.getState().document, items: [...old, ...events.map((event, i) => make(event, i >= 3)), ...history] } }); persistInbox();
}
