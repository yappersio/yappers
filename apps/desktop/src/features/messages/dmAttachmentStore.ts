// What this session knows of the files of direct messages it fetches (test round 1, T29h). The
// conversation page names a file's state, but a fetch runs for minutes and ends without an event,
// and the page is read again only for its newest messages. So every download goes through here:
// the store holds it as `downloading` while it runs and as `available` or `failed` when it ends,
// and every card of that file (in the timeline, in the shared-content panel) reads the same entry.
// A file the page already reports `available` needs none (`effectiveDmAttachment`).
//
// Keyed by content id, as the backend keys its own transfers. Module-level, so a download outlives
// the card and the conversation that started it: leaving the conversation does not stop it, and
// coming back finds the result.

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import { uiSound } from "../../app/sounds/uiSounds";
import type { ExpectedAttachmentMetadata } from "../../shared/files/attachmentSafety";
import { commandErrorCode } from "../../bridge/backend";
import {
  dmExportAttachment,
  dmFetchAttachment,
  type DmAttachmentSnapshot,
} from "../../bridge/dmAttachmentsBridge";

import { conversationQueryAdapter } from "./ConversationQueryAdapter";

export type DmTransfer =
  | { kind: "downloading" }
  | { kind: "failed"; code: string }
  | { kind: "available" };

export interface DmTransfersState {
  /** Oldest first; a settled entry past `REMEMBERED_TRANSFERS` is dropped, a running one never. */
  transfers: ReadonlyMap<string, DmTransfer>;
}

export const REMEMBERED_TRANSFERS = 256;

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
  /** The same file is already being fetched (a double click, or another card of it): nothing started. */
  | { kind: "running" };

export type DmSaveOutcome =
  | { kind: "saved"; destination: string }
  /** The user closed the folder picker. */
  | { kind: "cancelled" }
  | { kind: "failed"; code: string };

export interface DmTransferDependencies {
  fetch(peerAccountId: string, deliveryId: string, contentId: string): Promise<unknown>;
  export(peerAccountId: string, deliveryId: string, contentId: string, expected: ExpectedAttachmentMetadata): Promise<{ destination: string } | null>;
  /** A download ended: the conversation reads its files again. */
  settled(accountId: string, peerAccountId: string): void;
}

export interface DmTransfers {
  store: StoreApi<DmTransfersState>;
  download(target: DmFileTarget): Promise<DmDownloadOutcome>;
  /** Saves a downloaded file into a folder the user picks. */
  save(target: DmFileTarget, expected: ExpectedAttachmentMetadata): Promise<DmSaveOutcome>;
  /** Drops what the session knows of a file, so the page's own state speaks again. */
  forget(contentId: string): void;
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

  function forget(contentId: string): void {
    if (store.getState().transfers.get(contentId)?.kind === "downloading") return;
    put(contentId, null);
  }

  return {
    store,
    forget,
    async download(target) {
      if (store.getState().transfers.get(target.contentId)?.kind === "downloading") return { kind: "running" };
      put(target.contentId, { kind: "downloading" });
      let outcome: DmDownloadOutcome = { kind: "done" };
      try {
        await dependencies.fetch(target.peerAccountId, target.deliveryId, target.contentId);
        put(target.contentId, { kind: "available" });
        uiSound("transferDone");
      } catch (error) {
        const code = commandErrorCode(error);
        put(target.contentId, { kind: "failed", code });
        outcome = { kind: "failed", code };
      }
      dependencies.settled(target.accountId, target.peerAccountId);
      return outcome;
    },
    async save(target, expected) {
      try {
        const saved = await dependencies.export(target.peerAccountId, target.deliveryId, target.contentId, expected);
        return saved === null ? { kind: "cancelled" } : { kind: "saved", destination: saved.destination };
      } catch (error) {
        const code = commandErrorCode(error);
        // The device no longer holds it (cleaned up meanwhile): the page's state is the true one.
        if (code === "dm_attachment_not_downloaded") forget(target.contentId);
        return { kind: "failed", code };
      }
    },
  };
}

export const dmTransfers: DmTransfers = createDmTransfers({
  fetch: dmFetchAttachment,
  export: dmExportAttachment,
  settled: (accountId, peerAccountId) => void conversationQueryAdapter.refreshNewest(accountId, peerAccountId),
});

/** This session's entry for one file, or undefined. */
export function useDmTransfer(contentId: string): DmTransfer | undefined {
  return useStore(dmTransfers.store, (state) => state.transfers.get(contentId));
}

/**
 * The file as the reader should see it: what the page says, unless this session knows better. A
 * file the page reports `available` is; otherwise a running download reads `downloading`, a
 * failed one `failed` with its code, and a finished one `available`.
 */
export function effectiveDmAttachment(
  attachment: DmAttachmentSnapshot,
  transfer: DmTransfer | undefined,
): DmAttachmentSnapshot {
  if (transfer === undefined || attachment.state === "available") return attachment;
  switch (transfer.kind) {
    case "downloading":
      return { ...attachment, state: "downloading", failure: null };
    case "failed":
      return { ...attachment, state: "failed", failure: transfer.code };
    case "available":
      return { ...attachment, state: "available", failure: null };
  }
}
