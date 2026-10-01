import { beforeEach, describe, expect, it, vi } from "vitest";

import { uiSound } from "../../app/sounds/uiSounds";
import type { DmAttachmentSnapshot } from "../../bridge/dmAttachmentsBridge";

import {
  REMEMBERED_TRANSFERS,
  createDmTransfers,
  dmTransferKey,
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

const DOWNLOAD_METADATA = { fileName: "notes.txt", mediaType: "text/plain", plaintextBytes: 12 };

/** A fetch that answers only when the test says so. */
function manualFetch() {
  const calls: { resolve(): void; reject(error: unknown): void }[] = [];
  const fetch = vi.fn(
    (..._args: Parameters<DmTransferDependencies["fetch"]>) =>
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
  store.store.getState().transfers.get(dmTransferKey({ ...TARGET, contentId }, "manual", DOWNLOAD_METADATA));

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
  it("keeps manual downloads independent of a rejected automatic intent, including empty files", async () => {
    const { store, fetcher } = transfers();
    const automatic = store.download(TARGET, "automatic", DOWNLOAD_METADATA);
    const manual = store.download(TARGET, "manual", DOWNLOAD_METADATA);
    expect(fetcher.fetch).toHaveBeenCalledTimes(2);
    fetcher.calls[0]!.reject({ code: "attachment_automatic_download_limit" });
    await expect(automatic).resolves.toEqual({ kind: "failed", code: "attachment_automatic_download_limit" });
    expect(store.store.getState().transfers.get(dmTransferKey(TARGET, "automatic", DOWNLOAD_METADATA))).toBeUndefined();
    fetcher.calls[1]!.resolve();
    await expect(manual).resolves.toEqual({ kind: "done" });
    const empty = { ...DOWNLOAD_METADATA, plaintextBytes: 0 };
    const zero = store.download(TARGET, "manual", empty);
    expect(fetcher.fetch).toHaveBeenLastCalledWith(TARGET.peerAccountId, TARGET.deliveryId, TARGET.contentId, "manual", empty);
    fetcher.calls[2]!.resolve();
    await expect(zero).resolves.toEqual({ kind: "done" });
  });

  it("freezes request identity and raw metadata and isolates late results across accounts and descriptor edits", async () => {
    const { store, fetcher, settled } = transfers();
    const target = { ...TARGET };
    const metadata = { fileName: "notes\u061c.js", mediaType: "APPLICATION/JAVASCRIPT", plaintextBytes: 12 };
    const original = { ...metadata };
    const first = store.download(target, "manual", metadata);
    metadata.fileName = "edited.png";
    metadata.mediaType = "image/png";
    metadata.plaintextBytes = 128;
    target.accountId = "9".repeat(64);
    const second = store.download(target, "manual", metadata);
    expect(fetcher.fetch).toHaveBeenNthCalledWith(1, TARGET.peerAccountId, TARGET.deliveryId, TARGET.contentId, "manual", original);
    expect(Object.isFrozen(fetcher.fetch.mock.calls[0]![4])).toBe(true);
    fetcher.calls[0]!.resolve();
    await first;
    expect(store.store.getState().transfers.get(dmTransferKey(target, "manual", metadata))).toEqual({ kind: "downloading" });
    expect(settled).toHaveBeenCalledWith(TARGET.accountId, TARGET.peerAccountId);
    fetcher.calls[1]!.reject({ code: "attachment_fetch_intent_changed" });
    await second;
    expect(store.store.getState().transfers.get(dmTransferKey(TARGET, "manual", original))).toEqual({ kind: "available" });
    expect(store.store.getState().transfers.get(dmTransferKey(target, "manual", metadata))).toEqual({ kind: "failed", code: "attachment_fetch_intent_changed" });
  });
  it("holds a download as downloading while it runs and as available once it ends", async () => {
    const { store, fetcher } = transfers();
    const running = store.download(TARGET, "manual", DOWNLOAD_METADATA);
    expect(entry(store)).toEqual({ kind: "downloading" });
    expect(fetcher.fetch).toHaveBeenCalledWith(TARGET.peerAccountId, TARGET.deliveryId, TARGET.contentId, "manual", DOWNLOAD_METADATA);
    fetcher.calls[0]?.resolve();
    await expect(running).resolves.toEqual({ kind: "done" });
    expect(entry(store)).toEqual({ kind: "available" });
  });

  it("starts one fetch for a double click, or for a second card of the same file", async () => {
    const { store, fetcher } = transfers();
    const first = store.download(TARGET, "manual", DOWNLOAD_METADATA);
    await expect(store.download(TARGET, "manual", DOWNLOAD_METADATA)).resolves.toEqual({ kind: "running" });
    await expect(store.download({ ...TARGET, deliveryId: "e".repeat(32) }, "manual", DOWNLOAD_METADATA)).resolves.toEqual({ kind: "running" });
    expect(fetcher.fetch).toHaveBeenCalledTimes(1);
    fetcher.calls[0]?.resolve();
    await first;
  });

  it("remembers a failure with its code, and a later try starts a new fetch that clears it", async () => {
    const { store, fetcher } = transfers();
    const failing = store.download(TARGET, "manual", DOWNLOAD_METADATA);
    fetcher.calls[0]?.reject({ code: "dm_attachment_sender_unreachable" });
    await expect(failing).resolves.toEqual({ kind: "failed", code: "dm_attachment_sender_unreachable" });
    expect(entry(store)).toEqual({ kind: "failed", code: "dm_attachment_sender_unreachable" });

    const again = store.download(TARGET, "manual", DOWNLOAD_METADATA);
    expect(entry(store)).toEqual({ kind: "downloading" });
    fetcher.calls[1]?.resolve();
    await again;
    expect(fetcher.fetch).toHaveBeenCalledTimes(2);
    expect(entry(store)).toEqual({ kind: "available" });
  });

  it("reads a rejection without a code as an unavailable backend", async () => {
    const { store, fetcher } = transfers();
    const failing = store.download(TARGET, "manual", DOWNLOAD_METADATA);
    fetcher.calls[0]?.reject(new Error("boom"));
    await expect(failing).resolves.toEqual({ kind: "failed", code: "backend_unavailable" });
  });

  it("tells the conversation to read its files again when a download ends, either way", async () => {
    const { store, fetcher, settled } = transfers();
    const first = store.download(TARGET, "manual", DOWNLOAD_METADATA);
    expect(settled).not.toHaveBeenCalled();
    fetcher.calls[0]?.resolve();
    await first;
    expect(settled).toHaveBeenCalledWith(TARGET.accountId, TARGET.peerAccountId);
    const second = store.download({ ...TARGET, contentId: "f".repeat(64) }, "manual", DOWNLOAD_METADATA);
    fetcher.calls[1]?.reject({ code: "dm_attachment_transfer_failed" });
    await second;
    expect(settled).toHaveBeenCalledTimes(2);
  });

  it("keeps a download alive and readable after the conversation that started it was left", async () => {
    // Nothing here belongs to a card: the entry is the store's, so a card mounted later reads it.
    const { store, fetcher } = transfers();
    const running = store.download(TARGET, "manual", DOWNLOAD_METADATA);
    expect(entry(store)).toEqual({ kind: "downloading" });
    fetcher.calls[0]?.resolve();
    await running;
    expect(entry(store)).toEqual({ kind: "available" });
  });

  it("forgets a settled entry but never a running download", async () => {
    const { store, fetcher } = transfers();
    const running = store.download(TARGET, "manual", DOWNLOAD_METADATA);
    store.forget(TARGET, DOWNLOAD_METADATA);
    expect(entry(store)).toEqual({ kind: "downloading" });
    fetcher.calls[0]?.resolve();
    await running;
    store.forget(TARGET, DOWNLOAD_METADATA);
    expect(entry(store)).toBeUndefined();
  });

  it("remembers a bounded number of settled files and never drops a running one", async () => {
    const { store, fetcher } = transfers();
    const running = store.download({ ...TARGET, contentId: "run" }, "manual", DOWNLOAD_METADATA);
    for (let index = 0; index < REMEMBERED_TRANSFERS + 20; index += 1) {
      const done = store.download({ ...TARGET, contentId: `file-${index}` }, "manual", DOWNLOAD_METADATA);
      fetcher.calls[index + 1]?.resolve();
      await done;
    }
    const held = store.store.getState().transfers;
    expect(held.size).toBe(REMEMBERED_TRANSFERS);
    expect(held.get(dmTransferKey({ ...TARGET, contentId: "run" }, "manual", DOWNLOAD_METADATA))).toEqual({ kind: "downloading" });
    expect(held.has(dmTransferKey({ ...TARGET, contentId: "file-0" }, "manual", DOWNLOAD_METADATA))).toBe(false);
    expect(held.has(dmTransferKey({ ...TARGET, contentId: `file-${REMEMBERED_TRANSFERS + 19}` }, "manual", DOWNLOAD_METADATA))).toBe(true);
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
    const done = store.download(TARGET, "manual", DOWNLOAD_METADATA);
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

  it("keeps successful and failed automatic previews silent and leaves failed previews on the file card", async () => {
    const { store, fetcher } = transfers();
    const success = store.download(TARGET, "automatic", DOWNLOAD_METADATA);
    fetcher.calls[0]!.resolve();
    await success;
    const failure = store.download(TARGET, "automatic", DOWNLOAD_METADATA);
    fetcher.calls[1]!.reject({ code: "attachment_fetch_intent_changed" });
    await failure;
    expect(store.store.getState().transfers.get(dmTransferKey(TARGET, "automatic", DOWNLOAD_METADATA))).toBeUndefined();
    expect(uiSound).not.toHaveBeenCalled();
  });

  it("is heard once the download has ended, not while it runs", async () => {
    const { store, fetcher } = transfers();
    const running = store.download(TARGET, "manual", DOWNLOAD_METADATA);
    expect(uiSound).not.toHaveBeenCalled();
    fetcher.calls[0]?.resolve();
    await running;
    expect(vi.mocked(uiSound).mock.calls).toEqual([["transferDone"]]);
  });

  it("is silent for a download that failed and for a double click on one already running", async () => {
    const { store, fetcher } = transfers();
    const running = store.download(TARGET, "manual", DOWNLOAD_METADATA);
    await expect(store.download(TARGET, "manual", DOWNLOAD_METADATA)).resolves.toEqual({ kind: "running" });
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
