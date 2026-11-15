import { canonicalStore } from "../../state/canonical/canonicalStore";
import { conversationStore } from "../../features/messages/conversationStore";
import { dmCallLogStore } from "../../features/messages/calls/dmCallLogStore";
import { dmCallStore } from "../../features/messages/calls/dmCallStore";
import { scopedJoinsStore } from "../../features/scopedSpaces/scopedJoins";
import { scopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { SCOPED_SPACE_LIST_KEY } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { screenShareStore } from "../../features/screenShare/screenShareStore";
import { updateStore } from "../../features/updates/updateStore";
import { backupBuddyStore, refreshBackupBuddies } from "../../features/backup/backupBuddyStore";
import { listenForInvalidations } from "../../bridge/stateEvents";
import { readDmHistorySharePending } from "../../bridge/dmHistoryShareBridge";
import { callMessages } from "../../i18n/callMessages";
import { rangeText } from "../../features/messages/historyRequest/model";
import { publishInboxEvent } from "./inboxPublisher";
import { inboxStore } from "./inboxStore";
import { inboxKindEnabled } from "./inboxRegistry";
import { inboxPreferencesStore } from "./inboxPreferences";
import { followChannelLooks } from "./channelLookActivity";
import type { InboxSourceContext } from "./inboxSourceContext";
import { createInboxRelationshipSources } from "./inboxRelationshipSources";
import { createInboxContentSources } from "./inboxContentSources";
import { createInboxSpaceSources } from "./inboxSpaceSources";
import { createReportSources } from "./reportSources";
const quiet = { toast: false, sound: null } as const;
let requestSourceRefresh = () => {};
export function refreshInboxSources() {
  requestSourceRefresh();
}
/** Own subscriptions and lifetime; cohesive readers own individual source state. */
export function startInboxSources(
  accountId: string,
  view?: () => { pathname: string; attended: boolean },
  startedAt = Date.now(),
): () => void {
  let alive = true;
  let scheduled: ReturnType<typeof setTimeout> | null = null;
  const context: InboxSourceContext = {
    accountId,
    startedAt,
    view,
    active: () => alive,
    changed: new WeakSet(),
    schedule,
    emit(event, initial = false) {
      if (alive) publishInboxEvent(accountId, event, initial ? quiet : undefined);
    },
    allowed: (kind) => inboxKindEnabled(kind, inboxPreferencesStore.getState().preferences),
    spaceName(space) {
      const list = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
      return list?.kind === "spaceList"
        ? (list.spaces.find((row) => row.spaceId === space)?.name ?? "")
        : "";
    },
  };
  const joinsFacts: Record<string, string[]> = {};
  const reports = createReportSources(context);
  const relationships = createInboxRelationshipSources(context, joinsFacts);
  const content = createInboxContentSources(context, relationships.contacts);
  const spaces = createInboxSpaceSources(
    context,
    relationships.contacts,
    joinsFacts,
    content.readChannelMessages,
  );
  let readingHistory = false;
  async function readHistory() {
    if (readingHistory || !alive) return;
    readingHistory = true;
    try {
      const rows = await readDmHistorySharePending();
      if (!alive) return;
      const text = callMessages().messages.historyShare;
      for (const row of rows) {
        context.emit({
          id: `history-request:${row.requestId}`,
          kind: "historyRequest",
          at: row.receivedAtMs,
          actor: row.peerAccountId,
          context: rangeText(text, row.days),
          source: {
            type: "status",
            key: `history-request:${row.requestId}`,
            route: `/messages/classic/${row.peerAccountId}`,
          },
          ext: {
            days: row.days,
            expiresAtMs: row.expiresAtMs,
            deviceAddedAtMs: row.deviceAddedAtMs,
          },
        });
      }
    } catch {
      // A stopped backend or a signed-out account leaves the bell as it was.
    } finally {
      readingHistory = false;
    }
  }
  function schedule() {
    if (scheduled === null && alive) scheduled = setTimeout(read, 250);
  }
  function read() {
    scheduled = null;
    const inbox = inboxStore.getState();
    if (!alive || !inbox.ready || inbox.accountId !== accountId) return;
    const load = canonicalStore.getState().loadState;
    if (
      load.kind !== "ready" ||
      load.snapshot.account.state !== "ready" ||
      load.snapshot.account.accountId !== accountId
    )
      return;
    const snapshot = load.snapshot,
      account = snapshot.account;
    if (account.state !== "ready") return;
    const now = Date.now();
    relationships.read(account, snapshot, now);
    const spaceFacts = spaces.read(now);
    relationships.readRelated(now);
    content.read(now);
    relationships.reconcile({ ...spaceFacts, ...content.facts(), ...reports.read(now) });
    void readHistory();
  }
  const subscriptions = [
    followChannelLooks(schedule),
    canonicalStore.subscribe(schedule),
    scopedSpaceQueryStore.subscribe(schedule),
    scopedJoinsStore.subscribe(schedule),
    backupBuddyStore.subscribe(schedule),
    conversationStore.subscribe(schedule),
    dmCallLogStore.subscribe(schedule),
    dmCallStore.subscribe(schedule),
    updateStore.subscribe(schedule),
    screenShareStore.subscribe(schedule),
    inboxStore.subscribe(schedule),
  ];
  let unlisten: (() => void) | null = null;
  void listenForInvalidations((event) => {
    if (!alive || (event.accountId !== null && event.accountId !== accountId)) return;
    if (event.full && event.fullCause !== "command") {
      spaces.reset();
    }
    spaces.invalidateReadMarkers(event);
    if (event.full || event.scopes.some((scope) => scope.kind === "account")) {
      void refreshBackupBuddies().catch(() => {});
    }
    relationships.invalidateJoins(event);
    reports.invalidate(event);
    schedule();
  }).then(
    (stop) => {
      if (alive) unlisten = stop;
      else stop();
    },
    () => {},
  );
  const refresh = () => {
    void refreshBackupBuddies().catch(() => {});
    schedule();
  };
  requestSourceRefresh = schedule;
  // The minute tick reads only while the window shows; focusing it again reads at once.
  const timer = window.setInterval(() => {
    if (document.visibilityState !== "hidden") refresh();
  }, 60_000);
  window.addEventListener("focus", refresh);
  refresh();
  return () => {
    alive = false;
    if (scheduled !== null) clearTimeout(scheduled);
    spaces.stop();
    reports.stop();
    if (requestSourceRefresh === schedule) requestSourceRefresh = () => {};
    unlisten?.();
    subscriptions.forEach((stop) => stop());
    window.clearInterval(timer);
    window.removeEventListener("focus", refresh);
  };
}
