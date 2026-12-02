import type { PersonPresence } from "../../shared/presence/personPresence";
import { stableList, type MemberView } from "./memberSections";

function sameActivity(a: PersonPresence["activity"], b: PersonPresence["activity"]): boolean {
  return a === b || (a != null && b != null && a.kind === b.kind && a.name === b.name &&
    a.startedAtMs === b.startedAtMs);
}
function samePresence(a: PersonPresence | undefined, b: PersonPresence | undefined): boolean {
  return a === b || (a?.state === b?.state && a?.hidden === b?.hidden &&
    a?.lastSeenMs === b?.lastSeenMs && sameActivity(a?.activity, b?.activity));
}
function project(view: MemberView, presence: PersonPresence | undefined): MemberView {
  if (view.isLocal || presence === undefined || presence.state === "unknown") return view;
  const state = presence.hidden ? "offline" : presence.state;
  const lastSeenMs = state === "offline" && !presence.hidden ? presence.lastSeenMs : null;
  const path = state === "online" ? view.path : null, rttMs = state === "online" ? view.rttMs : null;
  const activity = state === "online" ? (presence.activity ?? null) : null;
  if (view.presence === state && view.lastSeenMs === lastSeenMs && view.path === path &&
      view.rttMs === rttMs && view.activity === activity) return view;
  return { ...view, presence: state, lastSeenMs, path, rttMs, activity };
}
/** A contact heartbeat touches only changed accounts, without formatting 5,000 offscreen labels. */
export function createMemberPersonPresenceProjection() {
  let base: readonly MemberView[] | null = null;
  let people: ReadonlyMap<string, PersonPresence> = new Map();
  let indexes = new Map<string, number>();
  let result: MemberView[] = [];
  return (views: readonly MemberView[], next: ReadonlyMap<string, PersonPresence>): MemberView[] => {
    const sameBase = base === views || (base?.length === views.length && views.every((view, i) => view === base![i]));
    if (!sameBase) {
      indexes = new Map(views.map((view, i) => [view.accountId, i]));
      result = stableList(result, views.map(view => project(view, next.get(view.accountId))));
    } else if (people !== next) {
      let changed: MemberView[] | null = null;
      for (const id of new Set([...people.keys(), ...next.keys()])) {
        if (samePresence(people.get(id), next.get(id))) continue;
        const index = indexes.get(id);
        if (index === undefined) continue;
        const projected = project(views[index]!, next.get(id));
        if (projected !== result[index]) { changed ??= [...result]; changed[index] = projected; }
      }
      if (changed !== null) result = changed;
    }
    base = views; people = next;
    return result;
  };
}
