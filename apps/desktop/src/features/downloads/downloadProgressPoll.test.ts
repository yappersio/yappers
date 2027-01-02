import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { attachmentDownloadProgress } from "../../bridge/downloadsBridge";
import { watchDownloadProgress } from "./downloadProgressPoll";
import { downloadsStore } from "./downloadsStore";
import { trackDownload } from "./trackDownload";

vi.mock("../../bridge/downloadsBridge", () => ({ attachmentDownloadProgress: vi.fn() }));

const row = (kind: "dm" | "space", id: string, receivedBytes: number) => ({ kind, id, receivedBytes, totalBytes: 100 });

beforeEach(() => {
  vi.useFakeTimers();
  downloadsStore.setState({ entries: [] });
  vi.mocked(attachmentDownloadProgress).mockReset().mockResolvedValue([row("dm", "a", 10), row("space", "b", 20), row("dm", "c", 30)]);
});
afterEach(() => vi.useRealTimers());

it("reads once a second for a tracked download, two retrying files and a Yapp together, and stops with the last", async () => {
  let finish!: () => void;
  const tracked = trackDownload({ accountId: "me", file: { kind: "dm", peerAccountId: "p", deliveryId: "d", contentId: "c" },
    fileName: "c.zip", mediaType: "application/zip", plaintextBytes: 100, senderName: "", received: true,
    source: { kind: "dm", peerName: "" }, listed: true }, () => new Promise((resolve) => { finish = () => resolve("done"); }));
  await vi.advanceTimersByTimeAsync(0);
  const seen = { first: vi.fn(), again: vi.fn(), yapp: vi.fn(), gone: vi.fn() };
  const stops = [watchDownloadProgress("dm", "a", seen.first), watchDownloadProgress("dm", "a", seen.again),
    watchDownloadProgress("space", "b", seen.yapp), watchDownloadProgress("space", "a", seen.gone)];
  vi.mocked(attachmentDownloadProgress).mockClear();
  await vi.advanceTimersByTimeAsync(3_000);
  expect(attachmentDownloadProgress).toHaveBeenCalledTimes(3);
  expect(seen.first).toHaveBeenLastCalledWith(row("dm", "a", 10));
  expect(seen.again).toHaveBeenLastCalledWith(row("dm", "a", 10));
  expect(seen.yapp).toHaveBeenLastCalledWith(row("space", "b", 20));
  expect(seen.gone).toHaveBeenLastCalledWith(null);
  expect(downloadsStore.getState().entries[0]?.receivedBytes).toBe(30);

  finish();
  await tracked;
  for (const stop of stops.slice(1)) stop();
  await vi.advanceTimersByTimeAsync(1_000);
  expect(attachmentDownloadProgress).toHaveBeenCalledTimes(4);
  stops[0]!();
  expect(vi.getTimerCount()).toBe(0);
});

it("reports nothing to who stopped listening while a read ran", async () => {
  let answer!: (rows: ReturnType<typeof row>[]) => void;
  vi.mocked(attachmentDownloadProgress).mockReturnValue(new Promise((resolve) => { answer = resolve; }));
  const report = vi.fn();
  watchDownloadProgress("dm", "a", report)();
  answer([row("dm", "a", 10)]);
  await vi.advanceTimersByTimeAsync(0);
  expect(report).not.toHaveBeenCalled();
});
