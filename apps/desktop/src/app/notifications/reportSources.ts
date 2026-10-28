import { mayReadReports, reportInvalidationSpace } from "../../features/reporting/reportPermissions";
import type { AppInvalidatedEvent } from "../../bridge/stateEvents";
import { privateReportFacts } from "../../bridge/reportingBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import { scopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { SCOPED_SPACE_LIST_KEY } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { groupDataSnapshot } from "../../features/groups/groupData";
import { inboxStore } from "./inboxStore";
import type { InboxSourceContext } from "./inboxSourceContext";
/** Bounded local command reads only. No report payload enters an inbox record. */
export function createReportSources(context: InboxSourceContext) {
  const facts: Record<string, Record<string, number>> = {};
  let flight = false,
    allDirty = true,
    stopped = false;
  const checked = new Map<string, number>();
  const dirty = new Set<string>();
  const seenSpaces = new Set<string>();
  const active = () =>
    !stopped && context.active()
      && scopedSpaceQueryStore.getState().accountId === context.accountId;
  function clear() {
    for (const id of Object.keys(facts)) delete facts[id];
    checked.clear();
    seenSpaces.clear();
    dirty.clear();
    allDirty = true;
  }
  function eligibleSpaces(): ScopedSpaceSummary[] {
    const list = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
    if (!active() || list?.kind !== "spaceList") return [];
    const groups = new Set(groupDataSnapshot().groups.map((group) => group.groupId));
    return list.spaces.filter(
      (space) => space.isMember && !space.archived && !groups.has(space.spaceId)
        && mayReadReports(space.permissions),
    );
  }
  async function update(now: number, due: ScopedSpaceSummary[]) {
    if (flight || !active() || !due.length) return;
    flight = true;
    try {
      readSpaces: for (const space of due) {
        if (!eligibleSpaces().some((s) => s.spaceId === space.spaceId)) continue;
        dirty.delete(space.spaceId);
        checked.set(space.spaceId, now);
        try {
          const rows = [];
          let cursor: string | null = null;
          for (let page = 0; page < 82; page++) {
            const result = await privateReportFacts(context.accountId, space.spaceId, cursor);
            if (!active()) return;
            if (checked.get(space.spaceId) !== now) continue readSpaces;
            rows.push(...result.rows);
            cursor = result.nextCursor;
            if (!cursor) break;
          }
          if (cursor) continue; // Incomplete snapshots never imply source absence.
          if (!eligibleSpaces().some((s) => s.spaceId === space.spaceId)) continue;
          facts[space.spaceId] = Object.fromEntries(rows.map((row) => [row.reportId, row.state]));
          for (const row of rows)
            if (row.state === 0 && context.allowed("reportReceived"))
              context.emit(
                {
                  id: `report:${space.spaceId}:${row.reportId}`,
                  kind: "reportReceived",
                  at: Math.min(now, row.createdAtMs),
                  actor: "",
                  context: "",
                  source: { type: "report", space: space.spaceId, report: row.reportId },
                  ext: {},
                },
                !seenSpaces.has(space.spaceId),
              );
          seenSpaces.add(space.spaceId);
        } catch (error) {
          if (
            active() &&
            checked.get(space.spaceId) === now &&
            ["scoped_rejected", "scoped_not_member"].includes(commandErrorCode(error))
          )
            facts[space.spaceId] = {};
        }
      }
    } finally {
      flight = false;
      if (active()) context.schedule();
    }
  }
  return {
    invalidate(event: AppInvalidatedEvent) {
      if (!active()) {
        clear();
        return;
      }
      if (event.full) allDirty = true;
      for (const scope of event.scopes) {
        const spaceId = reportInvalidationSpace(scope);
        if (spaceId !== null) dirty.add(spaceId);
      }
    },
    read(now: number) {
      if (!active()) {
        clear();
        return { reports: facts };
      }
      const list = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
      const ready = list?.kind === "spaceList" && list.status === "ready";
      const spaces = eligibleSpaces();
      const joined = new Set(spaces.map((space) => space.spaceId));
      const known = new Set([...Object.keys(facts), ...checked.keys(), ...seenSpaces, ...dirty]);
      for (const id of known) {
        if (joined.has(id)) continue;
        delete facts[id];
        checked.delete(id);
        seenSpaces.delete(id);
        dirty.delete(id);
      }
      const reports = { ...facts };
      const inbox = inboxStore.getState();
      // Absence is authoritative only once the directory is ready; retain no tombstone history.
      if (ready && inbox.accountId === context.accountId) {
        for (const item of inbox.document.items) {
          if (!item.outcome && item.source.type === "report" && !joined.has(item.source.space))
            reports[item.source.space] = {};
        }
      }
      if (ready && !flight) {
        if (allDirty) {
          for (const space of spaces) dirty.add(space.spaceId);
          allDirty = false;
        }
        const due = spaces.filter(
          (space) => dirty.has(space.spaceId)
            || now - (checked.get(space.spaceId) ?? -Infinity) >= 60_000,
        ).slice(0, 8);
        void update(now, due);
      }
      return { reports };
    },
    stop() {
      stopped = true;
      clear();
    },
  };
}
