import type { InboxEvent } from "./inboxModel";

export interface BuddyObservation {
  trustsBack: boolean;
  episode: number;
}
export type BuddyObservations = Record<string, BuddyObservation>;
export interface BuddyPickSource {
  accountId: string;
  trusted: boolean;
  trustsBack: boolean;
}

export function parseBuddyObservations(value: unknown): BuddyObservations {
  if (!value || typeof value !== "object" || Array.isArray(value)) return {};
  return Object.fromEntries(
    Object.entries(value)
      .slice(0, 500)
      .filter(
        ([, row]) =>
          row &&
          typeof row === "object" &&
          typeof row.trustsBack === "boolean" &&
          Number.isSafeInteger(row.episode) &&
          row.episode >= 0,
      ),
  );
}

/** A trust episode keeps its identity across restart; the caller owns the snapshot's phase. */
export function diffBuddyPicks(
  before: BuddyObservations,
  buddies: readonly BuddyPickSource[],
  names: ReadonlyMap<string, string>,
  now: number,
  phase: "baseline" | "live",
): { observed: BuddyObservations; events: { event: InboxEvent; quiet: boolean }[] } {
  const observed: BuddyObservations = {};
  const events: { event: InboxEvent; quiet: boolean }[] = [];
  for (const [peer, previous] of Object.entries(before)) {
    observed[peer] = { ...previous, trustsBack: false };
  }
  for (const buddy of buddies) {
    const previous = before[buddy.accountId];
    const picked = buddy.trustsBack && !previous?.trustsBack;
    const episode = (previous?.episode ?? 0) + (picked ? 1 : 0);
    observed[buddy.accountId] = { trustsBack: buddy.trustsBack, episode };
    if (!picked || buddy.trusted) continue;
    events.push({
      quiet: phase === "baseline",
      event: {
        id: `buddy:${buddy.accountId}:${episode}`,
        kind: "buddyPicked",
        at: now,
        actor: names.get(buddy.accountId) ?? "",
        context: "",
        source: { type: "buddy", peer: buddy.accountId },
        ext: {},
      },
    });
  }
  return { observed: Object.fromEntries(Object.entries(observed).slice(-500)), events };
}
