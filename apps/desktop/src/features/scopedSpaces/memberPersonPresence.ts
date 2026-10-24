import type { PersonPresence } from "../../shared/presence/personPresence";
import { stableList, type MemberView } from "./memberSections";
/** Same accepted friend's visible facts drive its badge, grouping and caption together. */
export function createMemberPersonPresenceProjection() {
  const cached = new WeakMap<MemberView, { signature: string; view: MemberView }>();
  let last: MemberView[] | null = null;
  // A refresh that changed no row keeps the last list, so the panel does not regroup it (R4-D-02).
  return (views: readonly MemberView[], presenceOf: (peer: string) => PersonPresence | null): MemberView[] => (last = stableList(last, views.map(view => {
    if (view.isLocal) return view;
    const presence = presenceOf(view.accountId);
    if (presence === null || presence.state === "unknown") return view;
    const state = presence.hidden ? "offline" : presence.state;
    const lastSeenMs = state === "offline" && !presence.hidden ? presence.lastSeenMs : null;
    const path = state === "online" ? view.path : null, rttMs = state === "online" ? view.rttMs : null;
    if (view.presence === state && view.lastSeenMs === lastSeenMs && view.path === path && view.rttMs === rttMs) return view;
    const signature = JSON.stringify([state, lastSeenMs, path, rttMs]);
    const previous = cached.get(view);
    if (previous?.signature === signature) return previous.view;
    const projected = { ...view, presence: state, lastSeenMs, path, rttMs };
    cached.set(view, { signature, view: projected }); return projected;
  })));
}
