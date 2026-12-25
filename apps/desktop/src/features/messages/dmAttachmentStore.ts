import { publishInboxEvent } from "../../app/notifications/inboxPublisher";
// What this session knows of the files of direct messages it fetches (test round 1, T29h). The
// conversation page names a file's state, but a fetch runs for minutes and ends without an event,
// and the page is read again only for its newest messages. So every download goes through here:
// the store holds it as `downloading` while it runs and as `available`, `failed` or `cancelled`
// when it ends, and every card of that file (in the timeline, in the shared-content panel) reads
// the same entry. A file the page already reports `available` needs none (`effectiveDmAttachment`).
//
// A download no device could serve just now ends as `waiting`: the backend fetches the file again on
// its own, and the page, read again at once, says so (`state: "waiting"`). The store keeps its own
// word for it only until that read is in, so a wait that ends later is the page's to tell.
//
// Cancelling a download (`cancel`) is the backend's: it stops the fetch by the id the fetch runs
// under, which only a fresh snapshot of the file carries, so `cancel` reads one. The fetch then
// rejects `attachment_fetch_cancelled`, and `download` settles the file as `cancelled` -- the
// card reads `not_downloaded` again, with no failure to show. A waiting file has no fetch: its wait
// is ended instead. A file the user stopped is not fetched automatically again in this session.
//
// Keyed by account, content id and descriptor, so a late result cannot color another account or
// edited descriptor. Module-level, so a download outlives
// the card and the conversation that started it: leaving the conversation does not stop it, and
// coming back finds the result.

import { useStore } from "zustand";
import { saveMobileExport } from "../../shared/platform/mobileAttachmentActions";
import { createStore, type StoreApi } from "zustand/vanilla";

import { uiSound } from "../../app/sounds/uiSounds";
import { attachmentMetadataKey, attachmentMetadataSnapshot, type AttachmentFetchPurpose, type ExpectedAttachmentMetadata } from "../../shared/files/attachmentSafety";
import { commandErrorCode, getConversationPageAround } from "../../bridge/backend";
import {
  DM_FETCH_CANCELLED_CODE,
  dmCancelAttachmentFetch,
  dmCancelAttachmentWait,
  dmExportAttachment,
  dmFetchAttachment,
  type DmAttachmentSnapshot,
} from "../../bridge/dmAttachmentsBridge";

import { conversationQueryAdapter } from "./ConversationQueryAdapter";

export type DmTransfer =
  | { kind: "downloading" }
  | { kind: "failed"; code: string }
  | { kind: "available" }
  /** No device could serve it now; the backend tries again. Held until the page says so itself. */
  | { kind: "waiting" }
  /** The user stopped it: the file is not downloaded, and nothing failed. */
  | { kind: "cancelled" };

export interface DmTransfersState {
  /** Oldest first; a settled entry past `REMEMBERED_TRANSFERS` is dropped, a running one never. */
  transfers: ReadonlyMap<string, DmTransfer>;
}

export const REMEMBERED_TRANSFERS = 256;

/**
 * How often `cancel` looks for the fetch's cancel id while this session's download is running but
 * has not registered one yet (the backend unlocks the device first), and how long it waits between.
 */
const CANCEL_LOOKUPS = 4;
const CANCEL_LOOKUP_DELAY_MS = 250;

/** The file a download or a save names: its DM in its conversation, and its own content id. */
export interface DmFileTarget {
  accountId: string;
  peerAccountId: string;
  deliveryId: string;
  contentId: string;
}

export type DmDownloadOutcome =
  | { kind: "done" }
  | { kind: "failed"; code: string }
  /** The user stopped it; not a failure. */
  | { kind: "cancelled" }
  /** No device could serve it now: the backend fetches it again by itself. Not a failure. */
  | { kind: "waiting" }
  /** The same file is already being fetched (a double click, or another card of it): nothing started. */
  | { kind: "running" };

export type DmSaveOutcome =
  | { kind: "saved"; destination: string }
  /** The user closed the folder picker. */
  | { kind: "cancelled" }
  | { kind: "failed"; code: string };

export type DmCancelOutcome =
  /** A running fetch was stopped, or a wait ended. */
  | { kind: "cancelled" }
  /** No fetch of the file ran any more, or a cancel of it is already out. */
  | { kind: "nothing" }
  | { kind: "failed"; code: string };

export interface DmTransferDependencies {
  fetch(peerAccountId: string, deliveryId: string, contentId: string, purpose: AttachmentFetchPurpose, expected: ExpectedAttachmentMetadata): Promise<{ waiting: boolean }>;
  /** The cancel id of the file's running fetch, read fresh from the backend; null when none runs. */
  cancelId(target: DmFileTarget): Promise<string | null>;
  cancel(peerAccountId: string, deliveryId: string, contentId: string, fetchCancelId: string): Promise<boolean>;
  /** Ends the file's wait for a device that can serve it; false when it did not wait. */
  cancelWait(peerAccountId: string, deliveryId: string, contentId: string): Promise<boolean>;
  wait(milliseconds: number): Promise<void>;
  export(peerAccountId: string, deliveryId: string, contentId: string, expected: ExpectedAttachmentMetadata): Promise<{ destination: string } | null>;
  /** A download ended: the conversation reads its files again. */
  settled(accountId: string, peerAccountId: string): void;
  /** Reads the file's own message again, wherever in the conversation it is. */
  reread(target: DmFileTarget): Promise<unknown>;
}

export interface DmTransfers {
  store: StoreApi<DmTransfersState>;
  download(target: DmFileTarget, purpose: AttachmentFetchPurpose, expected: ExpectedAttachmentMetadata): Promise<DmDownloadOutcome>;
  /** Stops the running download of a file; the download settles as cancelled. */
  cancel(target: DmFileTarget, expected: ExpectedAttachmentMetadata): Promise<DmCancelOutcome>;
  /** Saves a downloaded file into a folder the user picks. */
  save(target: DmFileTarget, expected: ExpectedAttachmentMetadata, isCurrent?: () => boolean): Promise<DmSaveOutcome>;
  /** Drops what the session knows of a file, so the page's own state speaks again. */
  forget(target: DmFileTarget, expected: ExpectedAttachmentMetadata): void;
}

export function dmTransferKey(target: Pick<DmFileTarget, "accountId" | "contentId">, purpose: AttachmentFetchPurpose, expected: ExpectedAttachmentMetadata): string {
  return JSON.stringify([target.accountId, target.contentId, purpose, attachmentMetadataKey(expected)]);
}

export function createDmTransfers(dependencies: DmTransferDependencies): DmTransfers {
  const store = createStore<DmTransfersState>()(() => ({ transfers: new Map() }));

  function put(contentId: string, transfer: DmTransfer | null): void {
    store.setState((state) => {
      const next = new Map(state.transfers);
      // Deleting first moves a re-entered file to the newest end.
      next.delete(contentId);
      if (transfer !== null) next.set(contentId, transfer);
      for (const [id, held] of next) {
        if (next.size <= REMEMBERED_TRANSFERS) break;
        if (held.kind !== "downloading") next.delete(id);
      }
      return { transfers: next };
    });
  }

  function isDownloading(target: DmFileTarget, expected: ExpectedAttachmentMetadata): boolean {
    return (["manual", "automatic"] as const).some(
      (purpose) => store.getState().transfers.get(dmTransferKey(target, purpose, expected))?.kind === "downloading",
    );
  }

  /** Files whose cancel is out (account and content id), so a second click starts nothing. */
  const cancelling = new Set<string>();
  /** Files the user stopped (account and content id): no automatic download starts them again. */
  const stopped = new Set<string>();
  const fileKey = (target: DmFileTarget): string => `${target.accountId}\n${target.contentId}`;

  /** Holds `transfer` for the file until its message was read again; the page speaks from then on. */
  async function putUntilReread(key: string, target: DmFileTarget, transfer: DmTransfer): Promise<void> {
    put(key, transfer);
    await dependencies.reread(target).catch(() => undefined);
    if (store.getState().transfers.get(key) === transfer) put(key, null);
  }

  async function findCancelId(target: DmFileTarget, expected: ExpectedAttachmentMetadata): Promise<string | null> {
    for (let attempt = 1; ; attempt += 1) {
      const id = await dependencies.cancelId(target);
      if (id !== null) return id;
      // A download this session started may not have registered its id yet.
      if (attempt === CANCEL_LOOKUPS || !isDownloading(target, expected)) return null;
      await dependencies.wait(CANCEL_LOOKUP_DELAY_MS);
    }
  }

  function forget(target: DmFileTarget, expected: ExpectedAttachmentMetadata): void {
    for (const purpose of ["manual", "automatic"] as const) {
      const key = dmTransferKey(target, purpose, expected);
      if (store.getState().transfers.get(key)?.kind !== "downloading") put(key, null);
    }
  }

  return {
    store,
    forget,
    async download(target, purpose, expected) {
      const request = Object.freeze({ ...target });
      const metadata = attachmentMetadataSnapshot(expected);
      const key = dmTransferKey(request, purpose, metadata);
      if (store.getState().transfers.get(key)?.kind === "downloading") return { kind: "running" };
      if (purpose === "manual") stopped.delete(fileKey(request));
      else if (stopped.has(fileKey(request))) return { kind: "cancelled" };
      // How an earlier download of the file ended says nothing about this one.
      forget(request, metadata);
      put(key, { kind: "downloading" });
      let outcome: DmDownloadOutcome = { kind: "done" };
      try {
        const { waiting } = await dependencies.fetch(request.peerAccountId, request.deliveryId, request.contentId, purpose, metadata);
        if (waiting) {
          void putUntilReread(key, request, { kind: "waiting" });
          return { kind: "waiting" };
        }
        put(key, { kind: "available" });
        if (purpose === "manual") uiSound("transferDone");
      } catch (error) {
        const code = commandErrorCode(error);
        if (code === DM_FETCH_CANCELLED_CODE) {
          put(key, { kind: "cancelled" });
          outcome = { kind: "cancelled" };
        } else {
          put(key, purpose === "automatic" ? null : { kind: "failed", code });
          outcome = { kind: "failed", code };
        }
      }
      if (metadata.plaintextBytes >= 10 * 1024 * 1024 && (outcome.kind === "done" || outcome.kind === "failed")) publishInboxEvent(request.accountId, {
        id: `download:${request.contentId}:${outcome.kind}`, kind: outcome.kind === "done" ? "downloadComplete" : "downloadFailed", at: Date.now(), actor: "", context: metadata.fileName,
        source: { type: "status", key: `download:${request.contentId}`, route: `/messages/classic/${request.peerAccountId}` }, ext: {},
      });
      dependencies.settled(request.accountId, request.peerAccountId);
      return outcome;
    },
    async cancel(target, expected) {
      const request = Object.freeze({ ...target });
      const metadata = attachmentMetadataSnapshot(expected);
      const running = fileKey(request);
      if (cancelling.has(running)) return { kind: "nothing" };
      cancelling.add(running);
      try {
        const id = await findCancelId(request, metadata);
        // A download this session started settles itself when its fetch rejects; the page may show
        // one it did not start (the app reloaded), which only this call can settle.
        const ours = isDownloading(request, metadata);
        const fetchStopped = id !== null &&
          await dependencies.cancel(request.peerAccountId, request.deliveryId, request.contentId, id);
        // No fetch ran, or it ended meanwhile: the file may wait.
        const waitEnded = !fetchStopped &&
          await dependencies.cancelWait(request.peerAccountId, request.deliveryId, request.contentId);
        if (!fetchStopped && !waitEnded) return { kind: "nothing" };
        stopped.add(running);
        if (waitEnded) void putUntilReread(dmTransferKey(request, "manual", metadata), request, { kind: "cancelled" });
        else if (!ours) put(dmTransferKey(request, "manual", metadata), { kind: "cancelled" });
        dependencies.settled(request.accountId, request.peerAccountId);
        return { kind: "cancelled" };
      } catch (error) {
        return { kind: "failed", code: commandErrorCode(error) };
      } finally {
        cancelling.delete(running);
      }
    },
    async save(target, expected, isCurrent = () => true) {
      const request = Object.freeze({ ...target });
      const metadata = attachmentMetadataSnapshot(expected);
      try {
        const saved = await saveMobileExport(() => dependencies.export(request.peerAccountId, request.deliveryId, request.contentId, metadata), metadata, isCurrent);
        return saved === null ? { kind: "cancelled" } : { kind: "saved", destination: saved.destination };
      } catch (error) {
        const code = commandErrorCode(error);
        // The device no longer holds it (cleaned up meanwhile): the page's state is the true one.
        if (code === "dm_attachment_not_downloaded") forget(request, metadata);
        return { kind: "failed", code };
      }
    },
  };
}

export const dmTransfers: DmTransfers = createDmTransfers({
  fetch: dmFetchAttachment,
  cancelId: async (target) => {
    const around = await getConversationPageAround(target.peerAccountId, target.deliveryId);
    const message = around.messages.find((held) => held.deliveryId === target.deliveryId);
    return message?.attachments.find((file) => file.contentId === target.contentId)?.fetchCancelId ?? null;
  },
  cancel: dmCancelAttachmentFetch,
  cancelWait: dmCancelAttachmentWait,
  wait: (milliseconds) => new Promise((resolve) => window.setTimeout(resolve, milliseconds)),
  export: dmExportAttachment,
  settled: (accountId, peerAccountId) => void conversationQueryAdapter.refreshNewest(accountId, peerAccountId),
  reread: ({ accountId, peerAccountId, deliveryId }) =>
    conversationQueryAdapter.refreshAfterChange(accountId, peerAccountId, deliveryId),
});

/** This session's entry for one file, or undefined. */
export function useDmTransfer(target: DmFileTarget, expected: ExpectedAttachmentMetadata): DmTransfer | undefined {
  const manual = dmTransferKey(target, "manual", expected);
  const automatic = dmTransferKey(target, "automatic", expected);
  return useStore(dmTransfers.store, (state) => state.transfers.get(manual) ?? state.transfers.get(automatic));
}

/**
 * The file as the reader should see it: what the page says, unless this session knows better. A
 * file the page reports `available` is; otherwise a running download reads `downloading`, one no
 * device could serve `waiting`, a failed one `failed` with its code unless the page says the file
 * waits, a finished one `available` and a cancelled one `not_downloaded`.
 */
export function effectiveDmAttachment(
  attachment: DmAttachmentSnapshot,
  transfer: DmTransfer | undefined,
): DmAttachmentSnapshot {
  if (transfer === undefined || attachment.state === "available") return attachment;
  switch (transfer.kind) {
    case "downloading":
      return { ...attachment, state: "downloading", failure: null };
    case "waiting":
      return { ...attachment, state: "waiting", failure: null, wait: attachment.wait ?? { receivedBytes: 0, retrying: false } };
    case "failed":
      if (attachment.state === "waiting") return attachment;
      return { ...attachment, state: "failed", failure: transfer.code };
    case "available":
      return { ...attachment, state: "available", failure: null };
    case "cancelled":
      return { ...attachment, state: "not_downloaded", failure: null, fetchCancelId: null, wait: null };
  }
}
