import { useEffect, useRef } from "react";

import {
  clearConversationHistory,
  commandErrorCode,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { beginModalAsyncOperation } from "../../shared/utility/modalAsyncOperation";
import { unnamedContactName } from "../people/personName";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { utilityStore } from "../../state/utility/utilityStore";
import {
  conversationKey,
  conversationStore,
} from "./conversationStore";

/**
 * "Clear history on this device?" (design-system 10.9): an alert dialog in
 * the confirmation service's shape -- Cancel first, the consequence as the
 * description, the scope as details -- that waits for the confirm word to
 * be typed, since the copy on this device cannot be brought back. The other
 * person's copy and other devices are untouched, and the copy says so. A
 * shared confirmation owns the exact-word check and keeps the field focused
 * and read-only while the clear runs.
 */
export function ClearConversationModal({
  sessionId,
  accountId,
  peerAccountId,
  displayName,
  onClose,
}: {
  sessionId: number;
  accountId: string;
  peerAccountId: string;
  displayName: string | null;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.messages;
  const ask = useConfirm();
  const mounted = useRef(false);
  const key = conversationKey(accountId, peerAccountId);
  const name =
    displayName ?? unnamedContactName({ accountId: peerAccountId, state: "accepted" }, messages);
  async function clear() {
    const operation = beginModalAsyncOperation(sessionId);
    if (operation === null) {
      return { ok: false, message: messages.common.confirm.invalidated } as const;
    }
    const generation = conversationStore.getState().beginClear(key);
    try {
      const response = await clearConversationHistory(peerAccountId);
      if (
        !conversationStore
          .getState()
          .applyClear(key, generation, response.revision)
      ) {
        operation.invalidate();
        return { ok: true } as const;
      }
      operation.complete();
      return { ok: true } as const;
    } catch (error) {
      conversationStore.getState().failClear(key, generation);
      return { ok: false, message: text.controlFailed(commandErrorCode(error)) } as const;
    } finally {
      operation.release();
    }
  }

  const latest = useRef({ clear, onClose });
  latest.current = { clear, onClose };
  useEffect(() => {
    mounted.current = true;
    let active = true;
    // Defer until after StrictMode's setup/cleanup replay, so only one request is queued.
    void Promise.resolve().then(async () => {
      if (!active) return;
      const result = await ask({
        title: text.clearThisDeviceTitle,
        description: text.clearThisDeviceDetail(name),
        details: <p data-type="caption">{text.clearThisDeviceBoundary}</p>,
        confirmLabel: text.confirmClearThisDevice,
        tone: "danger",
        typeToConfirm: {
          expected: text.clearConfirmWord,
          prompt: text.clearConfirmPrompt(text.clearConfirmWord),
        },
        target: {
          key: `clear:${sessionId}:${key}`,
          isCurrent: () => {
            const modal = utilityStore.getState().modal;
            return active && mounted.current && modal.status === "open" &&
              modal.sessionId === sessionId;
          },
        },
        action: () => latest.current.clear(),
      });
      if (active && result.status !== "confirmed") latest.current.onClose();
    });
    return () => {
      active = false;
      mounted.current = false;
    };
  }, [ask, key, name, sessionId, text]);
  return null;
}
/**
 * Marks the element that opened the clear dialog for this person, so the
 * dialog returns focus to it (the Utility Layer looks for the exact target
 * `conversation:<peer>` first): the header's More or the profile's Clear.
 */
export function markConversationClearOpener(opener: HTMLElement | null, peerAccountId: string) {
  const target = `conversation:${peerAccountId}`;
  for (const element of document.querySelectorAll<HTMLElement>("[data-focus-target]")) {
    if (element.dataset.focusTarget === target) delete element.dataset.focusTarget;
  }
  if (opener !== null) opener.dataset.focusTarget = target;
}
