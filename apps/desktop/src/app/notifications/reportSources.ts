import { mayReadReports, reportInvalidationSpace } from "../../features/reporting/reportPermissions";
import type { AppInvalidatedEvent } from "../../bridge/stateEvents";
import { privateReportFacts } from "../../bridge/reportingBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import { scopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { SCOPED_SPACE_LIST_KEY } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { groupDataSnapshot } from "../../features/groups/groupData";
import type { InboxSourceContext } from "./inboxSourceContext";
/** Bounded local command reads only. No report payload enters an inbox record. */
export function createReportSources(context: InboxSourceContext) {
  const facts: Record<string, Record<string, number>> = {};
  let flight = false,
    allDirty = true;
  const checked = new Map<string, number>();
  const dirty = new Set<string>();
  const seenSpaces = new Set<string>();
  async function update(now: number) {
    if (flight || !context.active()) return;
    const list = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
    if (list?.kind !== "spaceList" || list.status !== "ready") return;
    const groupIds = new Set(groupDataSnapshot().groups.map((group) => group.groupId));
    const joinedSpaces = list.spaces.filter(
      (space) => space.isMember && !space.archived && !groupIds.has(space.spaceId),
    );
    const spaces = joinedSpaces.filter((space) => mayReadReports(space.permissions));
    const joined = new Set(spaces.map((s) => s.spaceId));
    for (const space of Object.keys(facts)) if (!joined.has(space)) facts[space] = {};
    if (allDirty) {
      for (const space of spaces) dirty.add(space.spaceId);
      allDirty = false;
    }
    for (const id of dirty) if (!joined.has(id)) dirty.delete(id);
    const due = spaces
      .filter((s) => dirty.has(s.spaceId) || now - (checked.get(s.spaceId) ?? -Infinity) >= 60_000)
      .slice(0, 8);
    if (!due.length) return;
    flight = true;
    try {
      for (const space of due) {
        dirty.delete(space.spaceId);
        checked.set(space.spaceId, now);
        try {
          const rows = [];
          let cursor: string | null = null;
          for (let page = 0; page < 82; page++) {
            const result = await privateReportFacts(context.accountId, space.spaceId, cursor);
            if (!context.active()) return;
            rows.push(...result.rows);
            cursor = result.nextCursor;
            if (!cursor) break;
          }
          if (cursor) continue; // Incomplete snapshots never imply source absence.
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
            context.active() &&
            ["scoped_rejected", "scoped_not_member"].includes(commandErrorCode(error))
          )
            facts[space.spaceId] = {};
        }
      }
    } finally {
      flight = false;
      if (context.active()) context.schedule();
    }
  }
  return {
    invalidate(event: AppInvalidatedEvent) {
      if (event.full) allDirty = true;
      for (const scope of event.scopes) {
        const spaceId = reportInvalidationSpace(scope);
        if (spaceId !== null) dirty.add(spaceId);
      }
    },
    read(now: number) {
      void update(now);
      return { reports: facts };
    },
  };
}
