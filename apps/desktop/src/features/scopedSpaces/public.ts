// The group channel page's shared Space view/query surface, in its existing
// dependency order. Keep non-view consumers on their narrower modules.
export { ScopedChannelView } from "./ScopedChannelView";
export { scopedSpaceQueryStore, useScopedSpaceQuery } from "./scopedSpaceQueryStore";
export { scopedChannelsKey, scopedMembersKey, scopedChannelMessagesKey } from "./scopedSpaceQueryRuntime";
export { fetchScopedSpaceMembers } from "./scopedSpaceQueries";
export { useScopedRouteQuerySync } from "./scopedRouteQuerySync";
export { jumpToScopedMessage, type ScopedJumpOutcome } from "./scopedSearchJump";
