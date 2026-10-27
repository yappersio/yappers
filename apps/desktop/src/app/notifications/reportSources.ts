import { privateReportFacts } from "../../bridge/reportingBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import { scopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { SCOPED_SPACE_LIST_KEY } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { groupDataSnapshot } from "../../features/groups/groupData";
import type { InboxSourceContext } from "./inboxSourceContext";
/** Bounded local command reads only. No report payload enters an inbox record. */
export function createReportSources(context: InboxSourceContext) {
  const facts: Record<string,Record<string,number>> = {};
  let flight = false, checked = 0, position = 0;
  const seenSpaces = new Set<string>();
  async function update(now: number) {
    if (flight || now - checked < 5000 || !context.active()) return;
    const list = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
    if (list?.kind !== "spaceList" || list.status !== "ready") return;
    checked = now;flight = true;
    const groupIds = new Set(groupDataSnapshot().groups.map((group) => group.groupId));
    const joinedSpaces = list.spaces.filter((space) => space.isMember && !space.archived && !groupIds.has(space.spaceId));
    const spaces = joinedSpaces.filter((space) => space.permissions.some((p) => ["delete_others_messages","kick","ban"].includes(p)));
    const joined = new Set(spaces.map((s) => s.spaceId));
    for (const space of Object.keys(facts)) if (!joined.has(space)) facts[space] = {};
    try {
      for (let n = 0; n < Math.min(8,spaces.length); n++) {
        const space = spaces[(position+n)%spaces.length];
        try {
          const rows = [];let cursor: string|null = null;
          for (let page = 0; page < 6; page++) {
            const result = await privateReportFacts(context.accountId,space.spaceId,cursor);
            if (!context.active()) return;
            rows.push(...result.rows);cursor = result.nextCursor;if (!cursor) break;
          }
          if (cursor) continue; // Incomplete snapshots never imply source absence.
          facts[space.spaceId] = Object.fromEntries(rows.map((row) => [row.reportId,row.state]));
          for (const row of rows) if (row.state === 0 && context.allowed("reportReceived")) context.emit({id:`report:${space.spaceId}:${row.reportId}`,kind:"reportReceived",at:Math.min(now,row.createdAtMs),actor:"",context:"",source:{type:"report",space:space.spaceId,report:row.reportId},ext:{}},!seenSpaces.has(space.spaceId));
          seenSpaces.add(space.spaceId);
        } catch (error) {if (context.active() && ["scoped_rejected","scoped_not_member"].includes(commandErrorCode(error))) facts[space.spaceId] = {};}
      }
      position = spaces.length ? (position+8)%spaces.length : 0;
    } finally {flight = false;if (context.active()) context.schedule();}
  }
  return {read(now: number) {void update(now);return {reports:facts};}};
}
