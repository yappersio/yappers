import { expect, it } from "vitest";
import {
  ingestInbox,
  metadataInboxEvent,
  resolveInboxItem,
  type InboxEvent,
  type InboxItem,
} from "./inboxModel";
import { inboxDefinition } from "./inboxRegistry";

const event: InboxEvent = {
  id: "report:r:1",
  kind: "reportReceived",
  at: 1000,
  actor: "private reporter",
  context: "private note",
  source: { type: "report", space: "r", report: "1" },
  ext: { evidence: "secret" },
};
const item = {
  ...event,
  acknowledgedAt: null,
  outcome: null,
  count: 1,
  receipts: [event.id],
} as InboxItem;

it("registers reports in Spaces and strips identity, text and extra metadata", () => {
  expect(inboxDefinition("reportReceived").category).toBe("spaces");
  expect(metadataInboxEvent(event)).toMatchObject({ actor: "", context: "", ext: {} });
});
it("resolves terminal source truth, never absence while loading or reading the queue", () => {
  expect(resolveInboxItem(item, {})).toBe(null);
  const acknowledged = { ...item, acknowledgedAt: 1001 };
  expect(resolveInboxItem(acknowledged, { reports: { r: { "1": "open" } } })).toBe(null);
  expect(resolveInboxItem(item, { reports: { r: { "1": "dismissed" } } })).toBe("dismissed");
  expect(resolveInboxItem(item, { reports: { r: { "1": "resolved" } } })).toBe("handled");
  expect(resolveInboxItem(item, { reports: { r: {} } })).toBe("gone");
});
it("deduplicates catch-up replays by the stable report id", () => {
  const first = ingestInbox([], event, 1000);
  expect(ingestInbox(first, event, 1001)).toHaveLength(1);
  expect(ingestInbox(first, event, 1001)[0].count).toBe(1);
});
