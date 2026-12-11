import { useEffect, useSyncExternalStore } from "react";
import { commandErrorCode } from "../../bridge/commandErrors";
import { listGroups, groupCall, setGroupCallAttention, type GroupInfo, type GroupCall } from "../../bridge/groupsBridge";
import { scopedChannelMessages } from "../../bridge/scopedMessagesBridge";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { listenForInvalidations } from "../../bridge/stateEvents";
import { scopedSpacesDashboard, type ScopedSpaceDashboard } from "../../bridge/scopedSpacesDashboardBridge";
import { scopedListSpaces } from "../../bridge/scopedSpacesBridge";
import { notificationPreferencesStore } from "../../app/notifications/notificationPreferences";
import { currentSessions } from "../../state/session/currentSession";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { readChatPreferences, subscribeChatPreferences } from "./chatPreferences";
import { reusableGroupPreview } from "./chatModel";
import { groupReloadFor, mergeGroupReload, type GroupReload } from "./groupReload";

export interface GroupData { accountId: string | null; groups: readonly GroupInfo[]; calls: Readonly<Record<string, GroupCall>>; previews: Readonly<Record<string, ScopedMessage>>; spaces: readonly ScopedSpaceDashboard[]; spacesComplete: boolean; loading: boolean; errorCode: string | null; }
const EMPTY: GroupData = { accountId: null, groups: [], calls: {}, previews: {}, spaces: [], spacesComplete: false, loading: true, errorCode: null };
let value = EMPTY, generation = 0, requestRefresh: (() => void) | null = null;
const listeners = new Set<() => void>();
function emit(next: GroupData) { value = next; for (const listener of listeners) listener(); }
export function groupDataSnapshot(): GroupData { return value; }
export function subscribeGroupData(listener: () => void): () => void { listeners.add(listener); return () => listeners.delete(listener); }
export function refreshGroups(): void { requestRefresh?.(); }
/** #173: drops a locked group's held preview and call snapshot; the group row itself stays. */
export function purgeLockedGroupData(rooms: ReadonlySet<string>): void {
  const previews = Object.fromEntries(Object.entries(value.previews).filter(([id]) => !rooms.has(id)));
  const calls = Object.fromEntries(Object.entries(value.calls).filter(([id]) => !rooms.has(id)));
  if (Object.keys(previews).length === Object.keys(value.previews).length &&
      Object.keys(calls).length === Object.keys(value.calls).length) return;
  emit({ ...value, previews, calls });
}
export function useGroups(account: string): GroupData { return useSyncExternalStore(subscribeGroupData, () => value.accountId === account ? value : EMPTY, () => EMPTY); }

/** One account owner, with one outstanding read and one coalesced follow-up. */
export function useGroupsOwner(accountId: string): void {
  useEffect(() => {
    const mine = ++generation;
    let live = true, running = false, again: GroupReload = null, stopEvents: (() => void) | null = null;
    let attentionEpoch: number | null = null;
    const attention = new Map<string,string>();
    // The group revision each held preview was read at.
    let previewRevisions = new Map<string, number>();
    const active = () => live && generation === mine && currentSessions.getSnapshot()?.accountId === accountId;
    emit({ ...EMPTY, accountId });
    /** The Spaces' summary alone, after a change of a Space that is not a group. */
    async function loadSpaces() {
      const spaces = await scopedSpacesDashboard(accountId).then(rows => rows, () => null);
      if (!active() || !currentSessions.getSnapshot()?.current()) return;
      emit(spaces === null ? { ...value, spacesComplete: false } : { ...value, spaces, spacesComplete: true });
    }
    async function load(reload: Exclude<GroupReload, null> = "all") {
      if (!active()) return;
      if (running) { again = mergeGroupReload(again, reload); return; }
      running = true;
      if (reload === "spaces") {
        try { await loadSpaces(); } finally { running = false; drain(); }
        return;
      }
      try {
        const session = currentSessions.getSnapshot();
        if(attentionEpoch !== session?.epoch){attention.clear();attentionEpoch=session?.epoch ?? null;}
        const [groupsResult, spacesResult] = await Promise.allSettled([listGroups(), scopedSpacesDashboard(accountId)]);
        if (!active()) return;
        const groups = groupsResult.status === "fulfilled" ? groupsResult.value : value.groups;
        const previews: Record<string, ScopedMessage> = {}, calls: Record<string, GroupCall> = {};
        const revisions = new Map<string, number>();
        const queue = [...groups];
        const worker = async () => {
          while (queue.length && active()) {
            const group = queue.shift()!;
            const prefs = notificationPreferencesStore.getState().preferences;
            const chat = readChatPreferences(accountId);
            // The ring renderer only sees a snapshot after device-local attention
            // has reached the native owner; muted/DND calls keep their banner.
            try {
              const muted=prefs.mutedSpaces.includes(group.groupId) || chat.muted.includes(`group:${group.groupId}`);
              const next=`${muted}:${prefs.doNotDisturb}`;
              if(attention.get(group.groupId)!==next){await setGroupCallAttention(group.groupId,muted,prefs.doNotDisturb);if(session?.current())attention.set(group.groupId,next);}
              if (!active()) return;
              if (group.ongoingCall) calls[group.groupId] = await groupCall(group.groupId);
              if (group.previewOperationId) {
                const held = reusableGroupPreview(value.previews[group.groupId], previewRevisions.get(group.groupId), group);
                if (held) { previews[group.groupId] = held; revisions.set(group.groupId, group.revision); }
                else {
                  const page = await scopedChannelMessages(group.groupId, group.textChannelId, null, 1);
                  if (page.messages[0]?.createOperationId === group.previewOperationId) { previews[group.groupId] = page.messages[0]; revisions.set(group.groupId, group.revision); }
                }
              }
            } catch { /* unavailable keys/standing remain unavailable, never fabricated */ }
          }
        };
        await Promise.all([worker(), worker(), worker(), worker()]);
        if (!active() || !session?.current()) return;
        previewRevisions = revisions;
        emit({ accountId, groups, calls, previews, spaces: spacesResult.status === "fulfilled" ? spacesResult.value : value.spaces,
          spacesComplete: spacesResult.status === "fulfilled", loading: false,
          errorCode: groupsResult.status === "rejected" ? commandErrorCode(groupsResult.reason) : null });
        // A mute of a Space or group the account no longer holds is left over and would only fill
        // the mute lists up (a mute past the cap is refused). The Space directory counts Spaces this
        // device is still fetching too, and a directory past its bound is never whole: no pruning then.
        if (groupsResult.status === "fulfilled") {
          const directory = await scopedListSpaces().catch(() => null);
          if (!active() || !session?.current()) return;
          if (directory !== null && !directory.directoryOverflow) {
            notificationPreferencesStore.getState().pruneMissing(new Set([
              ...groups.map((group) => group.groupId),
              ...directory.spaces.map((space) => space.spaceId),
              ...directory.syncing.map((space) => space.spaceId),
            ]));
          }
        }
      } finally {
        running = false;
        drain();
      }
    }
    function drain() {
      const next = again;
      again = null;
      if (next !== null && active()) void load(next);
    }
    const refresh = () => { void load(); };
    requestRefresh = refresh;
    const prefsStop = notificationPreferencesStore.subscribe(refresh);
    const chatStop = subscribeChatPreferences(refresh);
    const visibility = () => { if (document.visibilityState === "visible") refresh(); };
    window.addEventListener("focus", refresh); document.addEventListener("visibilitychange", visibility);
    void listenForInvalidations(event => {
      if (!active() || (event.accountId !== null && event.accountId !== accountId)) return;
      if(event.full)attention.clear();
      const reload = groupReloadFor(event, value.groups);
      // The Spaces' summary feeds only the phone's Chats badge (`MobileChatModeRow`).
      if (reload === "all" || (reload === "spaces" && isMobileRuntime())) void load(reload);
    }).then(stop => { if (live) stopEvents = stop; else stop(); }, () => undefined);
    refresh();
    return () => { live = false; stopEvents?.(); prefsStop(); chatStop(); window.removeEventListener("focus", refresh); document.removeEventListener("visibilitychange", visibility); if (requestRefresh === refresh) requestRefresh = null; if (generation === mine) { ++generation; emit(EMPTY); } };
  }, [accountId]);
}
