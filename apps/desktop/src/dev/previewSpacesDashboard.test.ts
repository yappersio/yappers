import { invoke } from "@tauri-apps/api/core";
import { describe, expect, it, vi } from "vitest";
import { buildPreviewWorld, createScopedBackend, previewIds, type PreviewHost } from "../../e2e/preview/index.mjs";
import { scopedSpacesDashboard } from "../bridge/scopedSpacesDashboardBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
function backend() {
  const host: PreviewHost = { emit: () => undefined, revision: () => 1,
    accountId: () => previewIds.localAccountId, deviceId: () => previewIds.localDeviceId };
  const backend = createScopedBackend(buildPreviewWorld("default"), host);
  vi.mocked(invoke).mockImplementation((command, args) => backend.invoke(command, args));
  return backend;
}

describe("the labelled dashboard preview contract", () => {
  it("passes the production parser and returns consistent local counts with unique voice people", async () => {
    backend();
    const rows = await scopedSpacesDashboard(previewIds.localAccountId);
    expect(rows.length).toBeGreaterThan(1);
    for (const row of rows) {
      expect(row.unreadCount).toBe(row.channels.reduce((count, channel) => count + channel.unreadCount, 0));
      expect(row.mentionCount).toBe(row.channels.reduce((count, channel) => count + channel.mentionCount, 0));
      for (const channel of row.channels) expect(new Set(channel.participants.map((person) => person.accountId)).size).toBe(channel.participants.length);
    }
    expect(rows.some((row) => row.channels.some((channel) => channel.participants.length > 0))).toBe(true);
  });
  it("keeps disabled presence unknown instead of painting everyone offline", async () => {
    const preview = backend();
    await preview.invoke("set_presence_settings", { shareStatus: false, typingIndicators: true });
    const rows = await scopedSpacesDashboard(previewIds.localAccountId);
    expect(rows.every((row) => row.onlineCount === null)).toBe(true);
  });
});
