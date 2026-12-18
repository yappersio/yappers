// The rules the native side follows while the webview is paused (test round 2026-10-15 #3,
// `src-tauri/src/background_notify.rs`): a snapshot of this device's notification preferences,
// levels and chat mutes, the names a notice can show, and the wording as templates. Pushed
// whenever one of them may have changed and when the app leaves the screen; Rust keeps the last.

import { invoke } from "@tauri-apps/api/core";

import { notificationLevelsStore, spaceNotificationLevel } from "../app/notifications/notificationLevels";
import {
  activeTimedChatMutes,
  channelMuteKey,
  notificationPreferencesStore,
} from "../app/notifications/notificationPreferences";
import { channelMuteUntilKey, chatMuteKey, spaceMuteKey } from "../app/notifications/muteUntil";
import { readReadyAccount } from "../app/notifications/readAccount";
import { readChatPreferences } from "../features/groups/chatPreferences";
import { groupDataSnapshot } from "../features/groups/groupData";
import { contactNamer, groupLabel } from "../features/groups/groupMembers";
import { contactKnownName, knownMemberNames } from "../features/people/personName";
import { scopedSpaceQueryStore } from "../features/scopedSpaces/scopedSpaceQueryStore";
import { shortId } from "../shared/format/shortId";
import { SCOPED_SPACE_LIST_KEY, scopedChannelsKey, scopedMembersKey } from "../features/scopedSpaces/scopedSpaceQueryRuntime";
import { canonicalStore } from "../state/canonical/canonicalStore";
import { inboxEventGates } from "../app/notifications/inboxRegistry";
import { inboxPreferencesStore } from "../app/notifications/inboxPreferences";

/** The wording with `{space}`, `{channel}`, `{sender}`, `{text}` and `{name}` left to fill. */
export interface BackgroundCopy {
  newMessage: string; newMention: string; newMessages: string; summaryBody: string; channelTitle: string; channelOnlyTitle: string; channelBody: string;
  mentionBody: string; callTitle: string; callTitleHidden: string; callVideoTitle: string;
  callVideoTitleHidden: string; callBody: string; lockedTitle: string; lockedBody: string;
  /** The Android `dataSync` notice while files cross in the background. */
  transferChannel: string; transferTitle: string; transferBody: string;
  noticeOne: string; noticeMany: string;
  /** Yapp reminders (`webxdc/reminders.rs`): `{app}`/`{title}`, the hidden body, the missed summary (`{count}`/`{apps}`). */
  yappTitle: string; yappHiddenBody: string; yappMissedTitle: string; yappMissedBody: string;
  /** An unnamed group's name when none of its members' names is known; resolved here, never sent. */
  untitledGroup: string;
}

/** The most entries of one kind pushed; Rust refuses more than 4096. */
const MAX_ENTRIES = 2_048;
const POLICY_PUBLICATION_FAILED = "background_policy_publication_failed";
const POLICY_RETRY_DELAYS_MS = [250, 1_000, 4_000];

interface PolicyWrite {
  accountId: string | null;
  snapshot: string;
  retryTimer?: ReturnType<typeof setTimeout>;
}

let currentWrite: PolicyWrite | null = null;
let lastSnapshot: string | null = null;

const localNames = new WeakMap<readonly { isLocal: boolean; displayName: string | null }[], string | null>();
function localName(members: readonly { isLocal: boolean; displayName: string | null }[]): string | null {
  if (!localNames.has(members)) localNames.set(members, members.find(member => member.isLocal)?.displayName ?? null);
  return localNames.get(members) ?? null;
}

export function backgroundPolicy(accountId: string, copy: BackgroundCopy) {
  const preferences = notificationPreferencesStore.getState().preferences;
  const now = Date.now();
  const { untitledGroup: _untitled, ...wireCopy } = copy;
  const account = readReadyAccount(canonicalStore, accountId);
  if (account === null) return null;
  const muteActive = (key: string) => {
    const end = preferences.mutedUntil[key];
    return end === undefined || end > now;
  };
  const mutedSpaces = preferences.mutedSpaces.filter(room => muteActive(spaceMuteKey(room)));
  const mutedChannelKeys = new Set(preferences.mutedChannels);
  const mutedChannels = preferences.mutedChannels.filter(key => {
    const [spaceId = "", channelId = ""] = key.split("/", 2);
    const channel = channelMuteKey(spaceId, channelId);
    return mutedChannelKeys.has(channel) && muteActive(channelMuteUntilKey(channel));
  });
  // The webview's sweep timer can be paused for the whole suspension.
  // Native needs both the underlying level and the absolute mute deadline.
  const mutedUntil = { ...preferences.mutedUntil };
  const permanentChats = readChatPreferences(accountId).muted;
  for (const key of permanentChats) delete mutedUntil[chatMuteKey(key)];
  const unmutedPreferences = { ...preferences, mutedSpaces: [] };
  const notificationLevels = notificationLevelsStore.getState();
  const notificationLevel = (room: string) =>
    spaceNotificationLevel(unmutedPreferences, notificationLevels, room);
  const entries = scopedSpaceQueryStore.getState().entries;
  const memberNames = knownMemberNames(entries);
  const contacts: Record<string, string> = {};
  for (const contact of account.contacts.slice(0, MAX_ENTRIES)) {
    // Built outside React with no catalog: an unnamed friend keeps the short account id here.
    if (contact.state === "accepted") contacts[contact.accountId] = contactKnownName(contact, memberNames) || shortId(contact.accountId);
  }
  const ownNames = new Set<string>(account.displayName ? [account.displayName] : []);
  const levels: Record<string, string> = {};
  const spaces: Record<string, { name: string; group: boolean; channels: Record<string, string> }> = {};
  const list = entries[SCOPED_SPACE_LIST_KEY];
  for (const space of list?.kind === "spaceList" ? list.spaces.slice(0, MAX_ENTRIES) : []) {
    levels[space.spaceId] = notificationLevel(space.spaceId);
    const channels: Record<string, string> = {};
    const known = entries[scopedChannelsKey(space.spaceId)];
    for (const channel of known?.kind === "channels" ? known.channels.slice(0, MAX_ENTRIES) : []) channels[channel.channelId] = channel.name;
    spaces[space.spaceId] = { name: space.name, group: false, channels };
    const members = entries[scopedMembersKey(space.spaceId)];
    const name = members?.kind === "members" ? localName(members.members) : null;
    if (name) ownNames.add(name);
  }
  const groups = groupDataSnapshot(), namer = contactNamer(account.contacts);
  if (groups.accountId === accountId) {
    for (const group of groups.groups.slice(0, MAX_ENTRIES)) {
      if (group.archived) continue;
      const name = groupLabel(group, namer, copy.untitledGroup);
      spaces[group.groupId] = { name, group: true, channels: { [group.textChannelId]: name } };
      levels[group.groupId] = notificationLevel(group.groupId);
    }
  }
  return {
    accountId, enabled: preferences.desktop, showContent: preferences.showContent, doNotDisturb: preferences.doNotDisturb,
    eventsEnabled: inboxEventGates(inboxPreferencesStore.getState().preferences),
    mutedSpaces, mutedChannels, mutedUntil,
    mutedChats: [...new Set([...permanentChats, ...activeTimedChatMutes(preferences, now)])], levels, ownNames: [...ownNames].slice(0, MAX_ENTRIES),
    contacts, spaces, copy: wireCopy,
  };
}

async function publishPolicy(
  write: PolicyWrite,
  policy: ReturnType<typeof backgroundPolicy>,
  copy: BackgroundCopy,
  attempt: number,
): Promise<void> {
  try {
    await invoke("set_background_notify_policy", { policy });
  } catch (error) {
    if (currentWrite !== write) return;
    lastSnapshot = null;
    const delay = POLICY_RETRY_DELAYS_MS[attempt];
    if (error !== POLICY_PUBLICATION_FAILED || delay === undefined) return;
    write.retryTimer = setTimeout(() => {
      write.retryTimer = undefined;
      if (currentWrite === write) writePolicy(write.accountId, copy, attempt + 1);
    }, delay);
  }
}

function cancelPolicyRetry(): void {
  if (currentWrite?.retryTimer !== undefined) clearTimeout(currentWrite.retryTimer);
}

function writePolicy(accountId: string | null, copy: BackgroundCopy, attempt: number): void {
  if (currentWrite !== null && currentWrite.accountId !== accountId) {
    cancelPolicyRetry();
    currentWrite = null;
    lastSnapshot = null;
  }
  try {
    const policy = accountId === null ? null : backgroundPolicy(accountId, copy);
    // An account not loaded yet keeps the last snapshot; only a departed one clears it.
    if (accountId !== null && policy === null) return;
    const snapshot = JSON.stringify(policy);
    if (
      snapshot === lastSnapshot ||
      (currentWrite?.retryTimer !== undefined && snapshot === currentWrite.snapshot)
    ) {
      return;
    }
    cancelPolicyRetry();
    const write = { accountId, snapshot };
    currentWrite = write;
    lastSnapshot = snapshot;
    void publishPolicy(write, policy, copy, attempt);
  } catch {
    // A snapshot can be unavailable while account state changes.
  }
}

/** Sends the current snapshot. Each retry rebuilds it from the current preferences. */
export function pushBackgroundPolicy(accountId: string | null, copy: BackgroundCopy): void {
  writePolicy(accountId, copy, 0);
}
