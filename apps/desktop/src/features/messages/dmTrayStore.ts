// The DM composer's attachment tray (test round 1, T29h): the files a reader picked for one
// conversation and the work running on them. Module-level and keyed by conversation, like the
// drafts, so the picked files outlive the composer (a conversation switch and back finds them) and
// the composer lane's paste and drop can put files into the same tray. The backend owns the
// selection (`pick_dm_attachments`); this only holds its latest confirmed snapshot, and every
// change waits for the backend's answer: nothing is shown removed before it is.
//
// One piece of work at a time per tray: a pick, an addition, one file's removal, or clearing. A second
// call while one runs is refused, so a double click never starts two pickers or removes the wrong
// file, and a paste or a drop during a removal never runs beside it.

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import { commandErrorCode, type SpaceAttachmentSelection } from "../../bridge/backend";
import {
  discardDmAttachmentSelection,
  pickDmAttachments,
  removeDmAttachmentSelectionFile,
} from "../../bridge/dmAttachmentsBridge";
import { trayProblem } from "../../shared/ui/viewer/trayModel";
import type { AdoptOutcome } from "../composer/composerFiles";
import { isScopedAttachmentSelectionAbsent } from "../scopedSpaces/scopedAttachmentActions";

import type { DmSendFiles } from "./dmAttachmentModel";

export type DmTrayWork =
  | { kind: "picking" }
  /** A pasted or dropped file is being added (`adopt`). */
  | { kind: "adding" }
  | { kind: "removing"; index: number }
  | { kind: "clearing" }
  | { kind: "sending" };

export interface DmTray {
  /** The backend's latest confirmed snapshot of the picked files, or none. */
  selection: SpaceAttachmentSelection | null;
  work: DmTrayWork | null;
  /** How the last action failed, until the next one starts. */
  errorCode: string | null;
}

export const IDLE_TRAY: DmTray = { selection: null, work: null, errorCode: null };

/** A conversation, as the drafts and the send queue name it. */
export interface DmTrayTarget {
  accountId: string;
  peerAccountId: string;
}

export function dmTrayKey(target: DmTrayTarget): string {
  return `${target.accountId}:${target.peerAccountId}`;
}

export interface DmTrayState {
  trays: Readonly<Record<string, DmTray>>;
}

export interface DmTrayDependencies {
  /** The picked files, or null when the reader closed the picker. */
  pick(peerAccountId: string): Promise<SpaceAttachmentSelection | null>;
  /** What is left of the selection after dropping one file, or null when none is. */
  remove(
    peerAccountId: string,
    selection: SpaceAttachmentSelection,
    index: number,
  ): Promise<SpaceAttachmentSelection | null>;
  discard(peerAccountId: string, selectionToken: string): Promise<unknown>;
  now(): number;
}

/** What taking the tray's files for a send found. */
export type DmTrayTake =
  | { kind: "ready"; files: DmSendFiles }
  | { kind: "none" }
  /** A pick or a removal is running: the files are not final yet. */
  | { kind: "busy" }
  /** The backend dropped the selection meanwhile (it expires); the tray is emptied. */
  | { kind: "expired" }
  /** A file the send would refuse (empty, or over the limit): the tray keeps them, marked. */
  | { kind: "unsendable" };

export interface DmTrayController {
  store: StoreApi<DmTrayState>;
  pick(target: DmTrayTarget): Promise<void>;
  /**
   * Takes the selection a staging command answers with: a file pasted from the clipboard or dropped
   * by the operating system (test round 1, wave 4, the composer lane). `stage` runs as the tray's
   * one piece of work, given the selection the tray holds then and answering with the one to hold
   * instead; the backend has already changed its own by then, so the tray holds exactly what it
   * answered. A failure it throws shows as the tray's error, and the files held stay (unless the
   * backend says the selection is gone). Answers `busy`, and runs nothing, while other work runs.
   */
  adopt(
    target: DmTrayTarget,
    stage: (held: SpaceAttachmentSelection | null) => Promise<SpaceAttachmentSelection | null>,
  ): Promise<AdoptOutcome>;
  remove(target: DmTrayTarget, index: number): Promise<void>;
  clear(target: DmTrayTarget): Promise<void>;
  /**
   * Empties the tray at once and lets the backend drop its selection, whatever work runs: a late
   * answer of that work fills nothing, and what it staged is let go too. Files a send already took
   * go out.
   */
  forget(target: DmTrayTarget): void;
  /** Takes a selection the host already staged for this conversation (a Yapp's `sendToChat`). */
  /** Takes a Yapp's staged file only into an empty, idle tray; answers whether it was taken. */
  adoptExternal(target: DmTrayTarget, selection: SpaceAttachmentSelection): boolean;
  /**
   * Takes the files for a send: the tray empties, and the backend's selection is left for the
   * send to consume (a failed send keeps it for a retry).
   */
  takeForSend(target: DmTrayTarget): DmTrayTake;
  /**
   * Sends exactly the files of `checked`, the selection the sender looked at and agreed to; false,
   * and nothing is sent, when the tray holds another one by now. Session-only selections stay
   * visible and locked until the native send accepts them.
   */
  send(
    target: DmTrayTarget,
    checked: SpaceAttachmentSelection,
    send: (files: DmSendFiles) => Promise<void>,
  ): Promise<boolean>;
}

export function createDmTray(dependencies: DmTrayDependencies): DmTrayController {
  const store = createStore<DmTrayState>()(() => ({ trays: {} }));

  const trayOf = (key: string): DmTray => store.getState().trays[key] ?? IDLE_TRAY;

  function put(key: string, tray: DmTray): void {
    store.setState((state) => {
      const trays = { ...state.trays };
      // An idle tray holds nothing worth a place.
      if (tray.selection === null && tray.work === null && tray.errorCode === null) delete trays[key];
      else trays[key] = tray;
      return { trays };
    });
  }

  function letGo(target: DmTrayTarget, selection: SpaceAttachmentSelection): void {
    void dependencies.discard(target.peerAccountId, selection.selectionToken).catch(() => undefined);
  }

  /** Runs `work` on the tray unless one runs already; `finish` turns its answer into the tray after. */
  async function run<T>(
    target: DmTrayTarget,
    work: DmTrayWork,
    task: (tray: DmTray) => Promise<T>,
    finish: (tray: DmTray, result: { ok: true; value: T } | { ok: false; code: string }) => DmTray,
  ): Promise<void> {
    const key = dmTrayKey(target);
    const started = trayOf(key);
    if (started.work !== null) return;
    put(key, { ...started, work, errorCode: null });
    let result: { ok: true; value: T } | { ok: false; code: string };
    try {
      result = { ok: true, value: await task(started) };
    } catch (error) {
      result = { ok: false, code: commandErrorCode(error) };
    }
    if (trayOf(key).work !== work) {
      // The tray was forgotten meanwhile: what this work would have left in it is nobody's.
      const left = finish({ ...started, work: null }, result).selection;
      if (left !== null) letGo(target, left);
      return;
    }
    put(key, finish({ ...trayOf(key), work: null }, result));
  }

  return {
    store,
    pick(target) {
      return run(
        target,
        { kind: "picking" },
        async (tray) => {
          const picked = await dependencies.pick(target.peerAccountId);
          // A new pick replaces the files held: the backend lets go of the old selection.
          if (picked !== null && tray.selection !== null) {
            void dependencies.discard(target.peerAccountId, tray.selection.selectionToken).catch(() => undefined);
          }
          return picked;
        },
        (tray, result) => {
          if (!result.ok) return { ...tray, errorCode: result.code };
          // Closing the picker changes nothing.
          return result.value === null ? tray : { ...tray, selection: result.value };
        },
      );
    },
    async adopt(target, stage) {
      if (trayOf(dmTrayKey(target)).work !== null) return "busy";
      let failed = false;
      await run(
        target,
        { kind: "adding" },
        (tray) => stage(tray.selection),
        (tray, result) => {
          if (result.ok) return { ...tray, selection: result.value };
          failed = true;
          return {
            ...tray,
            selection: isScopedAttachmentSelectionAbsent(result.code) ? null : tray.selection,
            errorCode: result.code,
          };
        },
      );
      return failed ? "failed" : "added";
    },
    remove(target, index) {
      const held = trayOf(dmTrayKey(target)).selection;
      if (held === null || !Number.isInteger(index) || index < 0 || index >= held.files.length) {
        return Promise.resolve();
      }
      return run(
        target,
        { kind: "removing", index },
        (tray) => dependencies.remove(target.peerAccountId, tray.selection ?? held, index),
        (tray, result) => {
          if (result.ok) return { ...tray, selection: result.value };
          // A selection the backend no longer knows cannot be sent: the tray empties with the reason.
          return {
            ...tray,
            selection: isScopedAttachmentSelectionAbsent(result.code) ? null : tray.selection,
            errorCode: result.code,
          };
        },
      );
    },
    adoptExternal(target, selection) {
      const key = dmTrayKey(target);
      const held = trayOf(key);
      // MEDIUM-2: a Yapp's file never replaces what the reader picked, and never lands on a tray
      // with work in flight (a send, a clear). The Yapp's selection is let go instead.
      if (held.selection?.selectionToken === selection.selectionToken) return true;
      if (held.selection !== null || held.work !== null) {
        void dependencies.discard(target.peerAccountId, selection.selectionToken).catch(() => undefined);
        return false;
      }
      put(key, { ...held, selection, errorCode: null });
      return true;
    },
    clear(target) {
      const held = trayOf(dmTrayKey(target)).selection;
      if (held === null) return Promise.resolve();
      return run(
        target,
        { kind: "clearing" },
        (tray) => dependencies.discard(target.peerAccountId, (tray.selection ?? held).selectionToken),
        (tray, result) => {
          if (result.ok) return { ...tray, selection: null };
          return {
            ...tray,
            selection: isScopedAttachmentSelectionAbsent(result.code) ? null : tray.selection,
            errorCode: result.code,
          };
        },
      );
    },
    forget(target) {
      const key = dmTrayKey(target);
      const held = trayOf(key);
      put(key, IDLE_TRAY);
      if (held.selection !== null && held.work?.kind !== "sending") letGo(target, held.selection);
    },
    async send(target, checked, send) {
      const held = trayOf(dmTrayKey(target));
      if (held.work !== null || held.selection === null) return false;
      const selection = held.selection;
      if (selection.selectionToken !== checked.selectionToken || selection.generation !== checked.generation) {
        return false;
      }
      if (selection.files.some(file => trayProblem(Number(file.sizeBytes)) !== null)) return false;
      let accepted = false;
      await run(target, { kind: "sending" }, async () => {
        await send({ selection: { selectionToken: selection.selectionToken, generation: selection.generation },
          files: selection.files.map(file => ({ fileName: file.fileName, sizeBytes: Number(file.sizeBytes) })) });
      }, (tray, result) => {
        accepted = result.ok;
        return result.ok ? IDLE_TRAY : { ...tray, errorCode: result.code };
      });
      return accepted;
    },
    takeForSend(target) {
      const key = dmTrayKey(target);
      const tray = trayOf(key);
      const selection = tray.selection;
      if (selection === null) return { kind: "none" };
      if (tray.work !== null) return { kind: "busy" };
      if (Number(selection.expiresAtMs) <= dependencies.now()) {
        put(key, { ...IDLE_TRAY, errorCode: "space_attachment_selection_expired" });
        void dependencies.discard(target.peerAccountId, selection.selectionToken).catch(() => undefined);
        return { kind: "expired" };
      }
      if (selection.files.some((file) => trayProblem(Number(file.sizeBytes)) !== null)) {
        return { kind: "unsendable" };
      }
      put(key, IDLE_TRAY);
      return {
        kind: "ready",
        files: {
          selection: { selectionToken: selection.selectionToken, generation: selection.generation },
          files: selection.files.map((file) => ({ fileName: file.fileName, sizeBytes: Number(file.sizeBytes) })),
        },
      };
    },
  };
}

export const dmTray: DmTrayController = createDmTray({
  pick: (peerAccountId) => pickDmAttachments(peerAccountId),
  remove: async (peerAccountId, selection, index) =>
    (await removeDmAttachmentSelectionFile(peerAccountId, selection, index)).selection,
  discard: (peerAccountId, selectionToken) => discardDmAttachmentSelection(peerAccountId, selectionToken),
  now: () => Date.now(),
});

/** One conversation's tray. */
export function useDmTray(target: DmTrayTarget): DmTray {
  const key = dmTrayKey(target);
  return useStore(dmTray.store, (state) => state.trays[key] ?? IDLE_TRAY);
}
