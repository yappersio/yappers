// The 30-day reminder after a completed recovery: one quiet notification, once per reminder time,
// when the old folder is still beside the data folder. The journal owns the reminder time; the inbox
// owns whether it was already offered on this account, so a restart, a re-read or a removed row never
// produces a second one. Settings > Storage keeps the same reminder as a quiet line, not a toast.

import {
  addInboxEvent,
  inboxStore,
  rememberInboxObservation,
} from "../../app/notifications/inboxStore";
import { listOldData, salvageStatus } from "../../bridge/salvageBridge";

const OBSERVATION = "oldDataReminder";

/** Adds the one old-data notification when its reminder is due. Failures stay silent. */
export async function noteOldDataReminder(accountId: string): Promise<void> {
  const [status, rows] = await Promise.all([salvageStatus(), listOldData()]);
  const reminderAtMs = status.reminderAtMs;
  if (reminderAtMs === null || Date.now() < reminderAtMs) return;
  // A folder deleted by hand leaves the journal behind; only a listed folder is still there.
  if (status.source === null || !rows.some((row) => row.path === status.source)) return;
  const saved = inboxStore.getState().document.ext[OBSERVATION];
  if (saved === reminderAtMs) return;
  const id = `old-data-reminder:${reminderAtMs}`;
  const added = await addInboxEvent(accountId, {
    id,
    kind: "oldDataReminder",
    at: Date.now(),
    actor: "",
    context: "",
    source: { type: "status", key: id, route: "/settings/contribution" },
    ext: {},
  });
  const itemPresent = inboxStore
    .getState()
    .document.items.some((item) => item.id === id || item.receipts.includes(id));
  if (added || itemPresent) rememberInboxObservation(OBSERVATION, reminderAtMs);
}
