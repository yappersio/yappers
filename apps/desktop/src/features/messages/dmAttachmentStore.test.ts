import { beforeEach, describe, expect, it, vi } from "vitest";

import { uiSound } from "../../app/sounds/uiSounds";
import type { DmAttachmentSnapshot } from "../../bridge/dmAttachmentsBridge";

import {
  REMEMBERED_TRANSFERS,
  createDmTransfers,
  effectiveDmAttachment,
  type DmFileTarget,
  type DmTransferDependencies,
} from "./dmAttachmentStore";

vi.mock("../../app/sounds/uiSounds", () => ({ uiSound: vi.fn() }));
vi.mock("./ConversationQueryAdapter", () => ({
  conversationQueryAdapter: { refreshNewest: vi.fn() },
}));

const TARGET: DmFileTarget = {
  accountId: "a".repeat(64),
  peerAccountId: "b".repeat(64),
  deliveryId: "d".repeat(32),
  contentId: "c".repeat(64),
};

/** A fetch that answers only when the test says so. */
function manualFetch() {
  const calls: { resolve(): void; reject(error: unknown): void }[] = [];
  const fetch = vi.fn(
    () =>
      new Promise<unknown>((resolve, reject) => {
        calls.push({ resolve: () => resolve({ fetched: true }), reject });
      }),
  );
  return { calls, fetch };
}

function transfers(overrides: Partial<DmTransferDependencies> = {}) {
  const fetcher = manualFetch();
  const settled = vi.fn();
  const exported = vi.fn<DmTransferDependencies["export"]>();
  const store = createDmTransfers({
    fetch: fetcher.fetch,
    export: exported,
    settled,
    ...overrides,
  });
  return { store, fetcher, settled, exported };
}

const entry = (store: ReturnType<typeof transfers>["store"], contentId = TARGET.contentId) =>
  store.store.getState().transfers.get(contentId);

function snapshot(overrides: Partial<DmAttachmentSnapshot> = {}): DmAttachmentSnapshot {
  return {
    contentId: TARGET.contentId,
    fileName: "notes.txt",
    mediaType: "text/plain",
    plaintextBytes: 12,
    state: "not_downloaded",
    failure: null,
    ...overrides,
  };
}

describe("DM file downloads", () => {
  it("holds a download as downloading while it runs and as available once it ends", async () => {
    const { store, fetcher } = transfers();
    const running = store.download(TARGET);
    expect(entry(store)).toEqual({ kind: "downloading" });
    expect(fetcher.fetch).toHaveBeenCalledWith(TARGET.peerAccountId, TARGET.deliveryId, TARGET.contentId);
    fetcher.calls[0]?.resolve();
    await expect(running).resolves.toEqual({ kind: "done" });
    expect(entry(store)).toEqual({ kind: "available" });
  });

  it("starts one fetch for a double click, or for a second card of the same file", async () => {
    const { store, fetcher } = transfers();
    const first = store.download(TARGET);
    await expect(store.download(TARGET)).resolves.toEqual({ kind: "running" });
    await expect(store.download({ ...TARGET, deliveryId: "e".repeat(32) })).resolves.toEqual({ kind: "running" });
    expect(fetcher.fetch).toHaveBeenCalledTimes(1);
    fetcher.calls[0]?.resolve();
    await first;
  });

  it("remembers a failure with its code, and a later try starts a new fetch that clears it", async () => {
    const { store, fetcher } = transfers();
    const failing = store.download(TARGET);
    fetcher.calls[0]?.reject({ code: "dm_attachment_sender_unreachable" });
    await expect(failing).resolves.toEqual({ kind: "failed", code: "dm_attachment_sender_unreachable" });
    expect(entry(store)).toEqual({ kind: "failed", code: "dm_attachment_sender_unreachable" });

    const again = store.download(TARGET);
    expect(entry(store)).toEqual({ kind: "downloading" });
    fetcher.calls[1]?.resolve();
    await again;
    expect(fetcher.fetch).toHaveBeenCalledTimes(2);
    expect(entry(store)).toEqual({ kind: "available" });
  });

  it("reads a rejection without a code as an unavailable backend", async () => {
    const { store, fetcher } = transfers();
    const failing = store.download(TARGET);
    fetcher.calls[0]?.reject(new Error("boom"));
    await expect(failing).resolves.toEqual({ kind: "failed", code: "backend_unavailable" });
  });

  it("tells the conversation to read its files again when a download ends, either way", async () => {
    const { store, fetcher, settled } = transfers();
    const first = store.download(TARGET);
    expect(settled).not.toHaveBeenCalled();
    fetcher.calls[0]?.resolve();
    await first;
    expect(settled).toHaveBeenCalledWith(TARGET.accountId, TARGET.peerAccountId);
    const second = store.download({ ...TARGET, contentId: "f".repeat(64) });
    fetcher.calls[1]?.reject({ code: "dm_attachment_transfer_failed" });
    await second;
    expect(settled).toHaveBeenCalledTimes(2);
  });

  it("keeps a download alive and readable after the conversation that started it was left", async () => {
    // Nothing here belongs to a card: the entry is the store's, so a card mounted later reads it.
    const { store, fetcher } = transfers();
    const running = store.download(TARGET);
    expect(entry(store)).toEqual({ kind: "downloading" });
    fetcher.calls[0]?.resolve();
    await running;
    expect(entry(store)).toEqual({ kind: "available" });
  });

  it("forgets a settled entry but never a running download", async () => {
    const { store, fetcher } = transfers();
    const running = store.download(TARGET);
    store.forget(TARGET.contentId);
    expect(entry(store)).toEqual({ kind: "downloading" });
    fetcher.calls[0]?.resolve();
    await running;
    store.forget(TARGET.contentId);
    expect(entry(store)).toBeUndefined();
  });

  it("remembers a bounded number of settled files and never drops a running one", async () => {
    const { store, fetcher } = transfers();
    const running = store.download({ ...TARGET, contentId: "run" });
    for (let index = 0; index < REMEMBERED_TRANSFERS + 20; index += 1) {
      const done = store.download({ ...TARGET, contentId: `file-${index}` });
      fetcher.calls[index + 1]?.resolve();
      await done;
    }
    const held = store.store.getState().transfers;
    expect(held.size).toBe(REMEMBERED_TRANSFERS);
    expect(held.get("run")).toEqual({ kind: "downloading" });
    expect(held.has("file-0")).toBe(false);
    expect(held.has(`file-${REMEMBERED_TRANSFERS + 19}`)).toBe(true);
    fetcher.calls[0]?.resolve();
    await running;
  });
});

describe("saving a DM file", () => {
  const expectedMetadata = { fileName: "notes.txt", mediaType: "text/plain", plaintextBytes: 12 };
  it("reports where the file went", async () => {
    const { store, exported } = transfers();
    exported.mockResolvedValue({ destination: "C:\\Users\\Deniz\\Downloads\\notes.txt" });
    await expect(store.save(TARGET, expectedMetadata)).resolves.toEqual({
      kind: "saved",
      destination: "C:\\Users\\Deniz\\Downloads\\notes.txt",
    });
    expect(exported).toHaveBeenCalledWith(TARGET.peerAccountId, TARGET.deliveryId, TARGET.contentId, expectedMetadata);
  });

  it("is no failure when the reader closes the folder picker", async () => {
    const { store, exported } = transfers();
    exported.mockResolvedValue(null);
    await expect(store.save(TARGET, expectedMetadata)).resolves.toEqual({ kind: "cancelled" });
  });

  it("reports a failure with its code, and forgets the entry of a file the device no longer holds", async () => {
    const { store, fetcher, exported } = transfers();
    const done = store.download(TARGET);
    fetcher.calls[0]?.resolve();
    await done;
    expect(entry(store)).toEqual({ kind: "available" });

    exported.mockRejectedValue({ code: "dm_attachment_not_downloaded" });
    await expect(store.save(TARGET, expectedMetadata)).resolves.toEqual({ kind: "failed", code: "dm_attachment_not_downloaded" });
    expect(entry(store)).toBeUndefined();

    exported.mockRejectedValue({ code: "dm_attachment_storage_unavailable" });
    await expect(store.save(TARGET, expectedMetadata)).resolves.toEqual({
      kind: "failed",
      code: "dm_attachment_storage_unavailable",
    });
  });
});

describe("effectiveDmAttachment", () => {
  it("shows the page's own state when the session knows nothing", () => {
    expect(effectiveDmAttachment(snapshot(), undefined)).toEqual(snapshot());
  });

  it("shows a file the page holds as available whatever the session remembers", () => {
    const held = snapshot({ state: "available" });
    expect(effectiveDmAttachment(held, { kind: "failed", code: "dm_attachment_transfer_failed" })).toBe(held);
    expect(effectiveDmAttachment(held, { kind: "downloading" })).toBe(held);
  });

  it("lets a running, failed or finished download in this session override a stale page", () => {
    expect(effectiveDmAttachment(snapshot(), { kind: "downloading" }).state).toBe("downloading");
    expect(effectiveDmAttachment(snapshot(), { kind: "available" })).toMatchObject({
      state: "available",
      failure: null,
    });
    const failed = { kind: "failed", code: "dm_attachment_sender_unreachable" } as const;
    expect(effectiveDmAttachment(snapshot(), failed)).toMatchObject({
      state: "failed",
      failure: "dm_attachment_sender_unreachable",
    });
  });
});

describe("the interface sound of a downloaded file", () => {
  beforeEach(() => {
    vi.mocked(uiSound).mockClear();
  });

  it("is heard once the download has ended, not while it runs", async () => {
    const { store, fetcher } = transfers();
    const running = store.download(TARGET);
    expect(uiSound).not.toHaveBeenCalled();
    fetcher.calls[0]?.resolve();
    await running;
    expect(vi.mocked(uiSound).mock.calls).toEqual([["transferDone"]]);
  });

  it("is silent for a download that failed and for a double click on one already running", async () => {
    const { store, fetcher } = transfers();
    const running = store.download(TARGET);
    await expect(store.download(TARGET)).resolves.toEqual({ kind: "running" });
    fetcher.calls[0]?.reject({ code: "dm_attachment_unavailable" });
    await running;
    expect(uiSound).not.toHaveBeenCalled();
  });

  it("is silent for a save to disk, which has its own toast", async () => {
    const { store, exported } = transfers();
    exported.mockResolvedValue({ destination: "C:/Downloads" });
    await store.save(TARGET, { fileName: "notes.txt", mediaType: "text/plain", plaintextBytes: 12 });
    expect(uiSound).not.toHaveBeenCalled();
  });
});
