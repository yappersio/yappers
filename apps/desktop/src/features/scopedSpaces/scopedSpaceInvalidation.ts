// Maps an `app-state-changed` event's own invalidation scopes onto a
// refetch of whichever cached scoped entries that scope's own data could
// have changed (ADR 0055 plan slice S7b2a). A pure dispatcher, not a
// listener: the shell's invalidation owner manages the subscription and
// passes the event's `scopes` and `full` straight through.
//
// The Space list is fetched even if absent. Other cached entries are refetched: an entry
// nothing has fetched yet has nothing stale to refresh, and will read
// current data the first time something does fetch it -- the same
// "retained, visible, or mounted" principle
// `.archive/implementation/frontend-backend-integration.md` already states
// for the legacy path.

import type { InvalidationScope } from "../../bridge/stateEvents";
import { streamers } from "../screenShare/streamersStore";

import { scopedAuthorMembers } from "./scopedAuthorMembers";
import { loadScopedChannelMessages } from "./scopedChannelMessagesQuery";
import {
  fetchScopedChannelPermissions,
  refreshCachedScopedChannelPermissions,
} from "./scopedChannelPermissionsQuery";
import {
  fetchScopedChannelAccess,
  fetchScopedJoinRequests,
  fetchScopedSpaceChannels,
  fetchScopedSpaceList,
  fetchScopedSpaceMembers,
  fetchScopedSpaceModeration,
  fetchScopedSpaceRoles,
  refreshScopedSpaceMemberRows,
} from "./scopedSpaceQueries";
import { fetchScopedVoiceParticipants } from "./scopedVoiceParticipantsQuery";
import { scheduleScopedSpacesDashboardRefresh } from "./scopedSpacesDashboardQuery";
import {
  scopedChannelAccessKey,
  scopedChannelMessagesKey,
  scopedChannelsKey,
  scopedJoinRequestsKey,
  scopedMembersKey,
  scopedModerationKey,
  scopedRolesKey,
  scopedVoiceParticipantsKey,
  SCOPED_SPACE_LIST_KEY,
} from "./scopedSpaceQueryRuntime";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

function refetchCachedEntry(store: ScopedSpaceQueryStore, key: string): void {
  // A key only a Workspace window read, with no reader left, is not refetched in the background.
  // It is dropped instead, so a later reader of any kind (the notification watchers, moderation
  // checks, Space travel) finds nothing cached and fetches fresh rather than reading stale rows.
  if (!store.getState().shouldRefresh(key)) {
    store.getState().remove(key);
    return;
  }
  if (key === SCOPED_SPACE_LIST_KEY) {
    void fetchScopedSpaceList(store);
    return;
  }
  const entry = store.getState().entries[key];
  if (entry === undefined) return;
  switch (entry.kind) {
    case "spacesDashboard":
      scheduleScopedSpacesDashboardRefresh(store);
      return;
    case "spaceList":
      void fetchScopedSpaceList(store);
      return;
    case "channels":
      void fetchScopedSpaceChannels(store, entry.spaceId);
      return;
    case "members":
      void fetchScopedSpaceMembers(store, entry.spaceId);
      return;
    case "joinRequests":
      void fetchScopedJoinRequests(store, entry.spaceId);
      return;
    case "moderation":
      void fetchScopedSpaceModeration(store, entry.spaceId);
      return;
    case "roles":
      void fetchScopedSpaceRoles(store, entry.spaceId);
      return;
    case "channelAccess":
      void fetchScopedChannelAccess(store, entry.spaceId, entry.channelId);
      return;
    case "channelPermissions":
      void fetchScopedChannelPermissions(store, entry.spaceId, entry.channelId);
      return;
    case "voiceParticipants":
      void fetchScopedVoiceParticipants(store, entry.spaceId, entry.channelId);
      return;
    case "messages":
      // F2: only a channel on screen reads again; an off-screen one is marked stale and reads
      // when it is shown.
      if (store.getState().isLeased(key)) {
        void loadScopedChannelMessages(store, entry.spaceId, entry.channelId);
      } else if (entry.stale !== true) {
        store.getState().replace(key, { ...entry, stale: true });
      }
  }
}

/**
 * `scopes` is the event's own `InvalidationScope[]`; `full` is its own
 * `full` flag (a dropped/coalesced event, or the very first one), which
 * refetches every currently cached entry regardless of `scopes` -- mirroring
 * how a full snapshot event refreshes every mounted query on the legacy
 * path. `space {spaceId}` refetches the channels/categories entry, the
 * members entry, the join-requests entry, (ADR 0055 plan slice S36a) the
 * moderation entry, (ADR 0055 plan slice S36b) the roles entry and (7f) every
 * cached channel-permissions entry for that Space: every scoped mutation that
 * changes any of them (channel/category authoring, membership, a kick, ban,
 * unban or leave, a join request's approval or denial, a role write, a
 * permission override, an assignment or an Admin appointment)
 * publishes the Space's own general scope, and the wire protocol has no
 * separate member-list or join-requests scope
 * (see `src-tauri/src/invalidation.rs`'s `map_scope` and
 * `hub_app::scoped_room::join_request` -- every `StateInvalidationScope`
 * variant a membership, channel/category or join-request change can produce
 * folds to `InvalidationScope::Space`). `spaceChannel {spaceId, channelId}`
 * refetches that channel's message page -- the newest page, then (audit
 * FE-01) the rows around the reader's top row, which the notice made stale:
 * the scope names no message, so an edit, delete, reaction or pin of an
 * older row shows once the reader looks at it (`scopedChannelMessagesQuery.ts`)
 * -- (ADR 0055 plan slice S36c) its access list -- a grant or revocation
 * publishes the channel's own scope --
 * and (plan slice V9) a voice channel's participants: a device joining,
 * leaving or changing its mute or deafen publishes the channel's scope too.
 * So does a device going live or ending its screen share (T13), so the same scope
 * asks again who is live there (`screenShare/streamersStore.ts`, the LIVE badges).
 *
 * MC3 finding F1-d: a message commit or admission publishes only its
 * channel's scope, never the Space's, and a mark-read only the Space list's.
 * So `spaceChannel` also refetches the Space's channel list (its unread
 * counts), and a message refetches none of the members, roles, moderation
 * or join requests. Channel scopes go first, so the page the reader waits
 * for is first in the backend's queue; the loads coalesce per key.
 *
 * B4 splits the Space-wide kinds apart: `spaceMembers` patches the named member rows (or
 * reloads the list past 64), while `spaceRoles`, `spaceChannels` and `spaceModeration` each
 * refetch only their own list. `space` remains the broad scope for everything else.
 */
export function applyScopedInvalidation(
  store: ScopedSpaceQueryStore,
  scopes: readonly InvalidationScope[],
  full = false,
): void {
  if (full) {
    const keys = new Set([SCOPED_SPACE_LIST_KEY, ...Object.keys(store.getState().entries)]);
    for (const key of keys) {
      refetchCachedEntry(store, key);
    }
    streamers.refreshAllCached();
    scopedAuthorMembers.refreshAll();
    return;
  }
  const keys = new Set<string>();
  for (const scope of scopes) {
    if (scope.kind !== "spaceChannel") continue;
    streamers.refreshCached(scope.spaceId, scope.channelId);
    keys.add(scopedChannelMessagesKey(scope.spaceId, scope.channelId));
    keys.add(scopedChannelAccessKey(scope.spaceId, scope.channelId));
    keys.add(scopedVoiceParticipantsKey(scope.spaceId, scope.channelId));
    keys.add(scopedChannelsKey(scope.spaceId));
  }
  for (const scope of scopes) {
    switch (scope.kind) {
      case "spaceList":
        keys.add(SCOPED_SPACE_LIST_KEY);
        break;
      case "spaceMemberProfiles":
        // G7-01: a card changes its member's row alone: the rows named are patched, and only a
        // batch of more cards than a scope names reloads the member list, never the roles.
        if (scope.accountIds === null) keys.add(scopedMembersKey(scope.spaceId));
        else void refreshScopedSpaceMemberRows(store, scope.spaceId, scope.accountIds);
        scopedAuthorMembers.refresh(scope.spaceId, scope.accountIds);
        break;
      case "spaceMembers":
        // B4: a named batch patches those rows; a null batch is past 64 and reloads the list.
        if (scope.accountIds === null) keys.add(scopedMembersKey(scope.spaceId));
        else void refreshScopedSpaceMemberRows(store, scope.spaceId, scope.accountIds);
        scopedAuthorMembers.refresh(scope.spaceId, scope.accountIds);
        break;
      case "spaceRoles":
        keys.add(scopedRolesKey(scope.spaceId));
        break;
      case "spaceChannels":
        keys.add(scopedChannelsKey(scope.spaceId));
        // SPC-02: the room's first completed exchange publishes this scope. Re-read the Space's
        // cached channel pages too, so a channel view still catching up reads again at once
        // instead of waiting for its fallback timer (only an on-screen page reads; the rest are
        // marked stale).
        for (const [key, entry] of Object.entries(store.getState().entries)) {
          if (entry.kind === "messages" && entry.spaceId === scope.spaceId) keys.add(key);
        }
        break;
      case "spaceModeration":
        keys.add(scopedModerationKey(scope.spaceId));
        break;
      case "space":
        keys.add(scopedChannelsKey(scope.spaceId));
        keys.add(scopedMembersKey(scope.spaceId));
        keys.add(scopedJoinRequestsKey(scope.spaceId));
        keys.add(scopedModerationKey(scope.spaceId));
        keys.add(scopedRolesKey(scope.spaceId));
        refreshCachedScopedChannelPermissions(store, scope.spaceId);
        scopedAuthorMembers.refresh(scope.spaceId, null);
        break;
      default:
        break;
    }
  }
  for (const key of keys) refetchCachedEntry(store, key);
  // The dashboard summary is local-only and changes with text/read, membership, presence or
  // voice events. It is recomputed only while a dashboard is shown, once per burst and after the
  // loads above (R3-02).
  const dashboardSpaces = new Set<string>();
  for (const scope of scopes) {
    if (["space", "spaceChannel", "spacePresence", "spaceDashboard", "spaceMemberProfiles"].includes(scope.kind) && "spaceId" in scope) dashboardSpaces.add(scope.spaceId);
  }
  if (scopes.some((scope) => scope.kind === "spacesDashboard")) scheduleScopedSpacesDashboardRefresh(store);
  else if (dashboardSpaces.size) scheduleScopedSpacesDashboardRefresh(store, [...dashboardSpaces]);
  else if (scopes.some((scope) => scope.kind === "spaceList")) scheduleScopedSpacesDashboardRefresh(store);

}
