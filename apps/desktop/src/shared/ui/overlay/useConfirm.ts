// `useConfirm()` (design-system 7.5): asks through the one `ConfirmHost` in
// the Utility Layer. Requests queue first in, first out; the returned
// promise resolves exactly once and never rejects.

import { useCallback } from "react";
import { commandErrorCode } from "../../../bridge/commandErrors";
import { commandErrorMessage } from "../../../i18n/commandErrors";
import { preferredLocale } from "../../../i18n/locale";

import { createConfirmQueue, type ConfirmRequest, type ConfirmResult } from "./confirmQueue";
import { toast } from "./toast";

export type { ConfirmRequest, ConfirmResult, ConfirmTone } from "./confirmQueue";

/** The app's one confirmation queue, shown by `ConfirmHost`. */
export const confirmQueue = createConfirmQueue();

/** The click that asked, for `allowShiftSkip` (Shift+click deletes a message without asking). */
export interface ConfirmOrigin {
  shiftKey: boolean;
}

export type Confirm = <R>(request: ConfirmRequest<R>, from?: ConfirmOrigin) => Promise<ConfirmResult<R>>;

/** Runs a confirmed request without a dialog (Shift+click); a failure is reported in a toast. */
async function runSkipped<R>(request: ConfirmRequest<R>): Promise<ConfirmResult<R>> {
  if (request.action === undefined) return { status: "confirmed" };
  const result = await request.action(new AbortController().signal).catch(
    (error: unknown): { ok: false; message: string } => ({ ok: false, message: commandErrorMessage(
      preferredLocale(typeof document === "undefined" ? undefined : [document.documentElement.lang]),
      commandErrorCode(error),
    ) }),
  );
  if (result.ok) return { status: "confirmed", value: result.value };
  toast.show({ tone: "danger", title: request.confirmLabel, description: result.message });
  return { status: "cancelled" };
}

export function requestConfirm<R>(request: ConfirmRequest<R>, from?: ConfirmOrigin): Promise<ConfirmResult<R>> {
  if (request.target !== undefined && !request.target.isCurrent()) {
    return Promise.resolve({ status: "invalidated" });
  }
  if (request.password === undefined && request.allowShiftSkip === true && from?.shiftKey === true) return runSkipped(request);
  return confirmQueue.enqueue(request);
}

export function useConfirm(): Confirm {
  return useCallback(<R>(request: ConfirmRequest<R>, from?: ConfirmOrigin) => requestConfirm(request, from), []);
}
