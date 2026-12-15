// #173: when a chat is locked, or the Locked view closes, the webview drops what it holds of the
// locked chats. Their conversation windows, summaries, drafts, command recents, last chat,
// bell rows and Workspace panes go; pins, archive and mute stay in `chatPreferences`. A locked
// chat's draft lives only in the open session's composer, never in this module's map.

import { forgetCommandRecents } from "../../app/command/recents";
import { inboxStore, removeInboxItem } from "../../app/notifications/inboxStore";
import type { InboxSource } from "../../app/notifications/inboxModel";
import { readChatPreferences, updateChatPreferences } from "../groups/chatPreferences";
import type { ChatKey } from "../groups/chatModel";
import { purgeLockedGroupData } from "../groups/groupData";
import { conversationKey, conversationStore } from "../messages/conversationStore";
import { conversationDrafts } from "../composer/conversationDrafts";
import { dmDraftKey } from "../messages/dmDrafts";
import { dmSummaryStore } from "../messages/useDmSummaries";
import { workspaceStore } from "../workspaces/state/workspaceStore";
import { accountStorage } from "../../shared/storage/scopedStorage";
import { clearSystemNotifications } from "../../bridge/notificationBridge";

function peersOf(keys: ReadonlySet<ChatKey>): Set<string> {
  return new Set([...keys].filter((key) => key.startsWith("dm:")).map((key) => key.slice(3)));
}

function roomsOf(keys: ReadonlySet<ChatKey>): Set<string> {
  return new Set([...keys].filter((key) => key.startsWith("group:")).map((key) => key.slice(6)));
}

function sourceMatches(source: InboxSource, peers: ReadonlySet<string>, rooms: ReadonlySet<string>): boolean {
  switch (source.type) {
    case "direct":
    case "invite":
    case "call":
      return peers.has(source.peer);
    case "channel":
      return rooms.has(source.space);
    default:
      return false;
  }
}

/**
 * Drops every local trace of `keys` for `accountId`. Idempotent: the caller may run it when the
 * lock changes and again when the session closes.
 */
export function purgeChatLockTraces(accountId: string, keys: ReadonlySet<ChatKey>): void {
  if (keys.size === 0) return;
  const peers = peersOf(keys);
  const rooms = roomsOf(keys);

  // The OS keeps a delivered notice after the app hides the chat. Clear the desktop history of
  // each locked DM (the host lock command clears every platform's notices as well).
  for (const peer of peers) {
    void clearSystemNotifications({
      accountId,
      target: { kind: "direct", peerAccountId: peer },
    }).catch(() => undefined);
  }

  const conversations = conversationStore.getState();
  if (conversations.accountId === accountId) {
    const entries = { ...conversations.entries };
    let changed = false;
    for (const peer of peers) {
      const key = conversationKey(accountId, peer);
      if (key in entries) {
        delete entries[key];
        changed = true;
      }
    }
    if (changed) conversationStore.setState({ entries });
  }

  const summaries = dmSummaryStore.getState();
  if (summaries.accountId === accountId) {
    const entries = { ...summaries.entries };
    let changed = false;
    for (const peer of peers) {
      if (peer in entries) {
        delete entries[peer];
        changed = true;
      }
    }
    if (changed) dmSummaryStore.setState({ entries });
  }

  for (const peer of peers) conversationDrafts.forget(dmDraftKey(conversationKey(accountId, peer)));

  forgetCommandRecents(accountStorage, accountId, (destination) => {
    if (!destination.startsWith("message:")) return false;
    const peer = destination.slice("message:".length);
    return peers.has(peer);
  });

  const prefs = readChatPreferences(accountId);
  if (prefs.lastChat !== null && keys.has(prefs.lastChat)) {
    updateChatPreferences(accountId, (current) => ({ ...current, lastChat: null }));
  }

  const bell = inboxStore.getState();
  if (bell.accountId === accountId) {
    for (const item of bell.document.items) {
      if (sourceMatches(item.source, peers, rooms) || (item.readSources ?? []).some((source) => sourceMatches(source, peers, rooms))) {
        removeInboxItem(item.id);
      }
    }
  }

  purgeLockedGroupData(rooms);
  workspaceStore.purgeSources((source) => {
    switch (source.kind) {
      case "dm":
        return peers.has(source.peerId);
      case "group":
        return rooms.has(source.groupId);
      case "pins":
      case "files": {
        const inner = source.source;
        if (inner.kind === "dm") return peers.has(inner.peerId);
        return inner.kind === "group" ? rooms.has(inner.groupId) : false;
      }
      default:
        return false;
    }
  });
}

/** Whether a bell source names one of `keys`. */
export function sourceIsLocked(source: InboxSource, keys: ReadonlySet<ChatKey>): boolean {
  return sourceMatches(source, peersOf(keys), roomsOf(keys));
}
