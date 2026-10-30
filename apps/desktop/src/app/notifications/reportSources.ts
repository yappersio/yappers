import { REPORT_MAX_PAGES } from "../../features/reporting/reportModel";
import type { ReportState } from "../../features/reporting/reportModel";
import {
  mayReadReports,
  reportInvalidationSpace,
} from "../../features/reporting/reportPermissions";
import type { AppInvalidatedEvent } from "../../bridge/stateEvents";
import { privateReportFacts } from "../../bridge/reportingBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import { scopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { SCOPED_SPACE_LIST_KEY } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { groupDataSnapshot } from "../../features/groups/groupData";
import type { InboxSourceContext } from "./inboxSourceContext";
/** Bounded local command reads only. No report payload enters an inbox record. */
export function createReportSources(context: InboxSourceContext) {
  const spaces = new Map<string, {
    checked: number;
    seen: boolean;
    dirty: boolean;
    facts?: Record<string, ReportState>;
  }>();
  let flight = false;
  let stopped = false;
  const active = () => !stopped && context.active()
    && scopedSpaceQueryStore.getState().accountId === context.accountId;
  function eligibleSpaces(): ScopedSpaceSummary[] {
    const list = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
    if (!active() || list?.kind !== "spaceList") return [];
    const groups = new Set(groupDataSnapshot().groups.map((group) => group.groupId));
    return list.spaces.filter(
      (space) => space.isMember && !space.archived && !groups.has(space.spaceId)
        && mayReadReports(space.permissions),
    );
  }
  async function update(now: number, due: string[]) {
    if (flight || !active() || !due.length) return;
    flight = true;
    try {
      readSpaces: for (const id of due) {
        const entry = spaces.get(id);
        if (!entry || !eligibleSpaces().some((s) => s.spaceId === id)) continue;
        entry.dirty = false;
        entry.checked = now;
        try {
          const rows = [];
          let cursor: string | null = null;
          for (let page = 0; page < REPORT_MAX_PAGES; page++) {
            const result = await privateReportFacts(context.accountId, id, cursor);
            if (!active()) return;
            if (spaces.get(id) !== entry) continue readSpaces;
            rows.push(...result.rows);
            cursor = result.nextCursor;
            if (!cursor) break;
          }
          if (cursor) continue; // Incomplete snapshots never imply source absence.
          if (!eligibleSpaces().some((s) => s.spaceId === id)) continue;
          entry.facts = Object.fromEntries(rows.map((row) => [row.reportId, row.state]));
          for (const row of rows)
            if (row.state === "open" && context.allowed("reportReceived"))
              context.emit(
                {
                  id: `report:${id}:${row.reportId}`,
                  kind: "reportReceived",
                  at: Math.min(now, row.createdAtMs),
                  actor: "",
                  context: "",
                  source: { type: "report", space: id, report: row.reportId },
                  ext: {},
                },
                !entry.seen,
              );
          entry.seen = true;
        } catch (error) {
          if (
            active() &&
            spaces.get(id) === entry &&
            ["scoped_rejected", "scoped_not_member"].includes(commandErrorCode(error))
          )
            entry.facts = {};
        }
      }
    } finally {
      flight = false;
      if (active()) context.schedule();
    }
  }
  return {
    invalidate(event: AppInvalidatedEvent) {
      if (!active()) return spaces.clear();
      if (event.full) for (const entry of spaces.values()) entry.dirty = true;
      for (const scope of event.scopes) {
        const id = reportInvalidationSpace(scope);
        const entry = id === null ? undefined : spaces.get(id);
        if (entry) entry.dirty = true;
      }
    },
    read(now: number) {
      if (!active()) {
        spaces.clear();
        return { reports: {} };
      }
      const list = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
      const ready = list?.kind === "spaceList" && list.status === "ready";
      const eligible = new Set(eligibleSpaces().map((space) => space.spaceId));
      for (const id of spaces.keys()) if (!eligible.has(id)) spaces.delete(id);
      for (const id of eligible)
        if (!spaces.has(id)) spaces.set(id, { checked: -Infinity, seen: false, dirty: true });
      const reports = Object.fromEntries(
        [...spaces].filter(([, entry]) => entry.facts !== undefined)
          .map(([id, entry]) => [id, entry.facts!]),
      );
      if (ready && !flight)
        void update(now, [...spaces].filter(([, e]) => e.dirty || now - e.checked >= 60_000)
          .slice(0, 8).map(([id]) => id));
      return { reports, reportSpaces: ready ? eligible : undefined };
    },
    stop() {
      stopped = true;
      spaces.clear();
    },
  };
}
