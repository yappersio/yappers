import { useEffect, useRef, type RefObject } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { toast, type ToastId, type ToastOptions } from "../../shared/ui/overlay/toast";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { loadScopedVoiceDevices } from "./scopedVoiceActions";
import { scopedVoiceStore } from "./scopedVoiceStore";

interface Owner {
  root(): HTMLElement | null;
  messages(): MessageCatalog;
}

interface FeedbackGroup {
  accountId: string;
  activation: number;
  owners: Owner[];
  elements(): HTMLElement[];
  refresh(): void;
  dispose(): void;
}

// Only mounted settings/page popovers share this group. The last owner removes its subscription,
// toast and callbacks; no DOM nodes or completed account sessions remain registered.
let activeGroup: FeedbackGroup | null = null;

function createGroup(accountId: string, activation: number): FeedbackGroup {
  let id: ToastId | null = null;
  let fingerprint = "";
  let frame: number | null = null;
  let disposed = false;
  let suppressed = false;
  let previousStatus: string | null = null;
  const owners: Owner[] = [];

  function current() {
    const state = scopedVoiceStore.getState();
    const canonical = canonicalStore.getState().loadState;
    return !disposed && owners.length > 0 && state.accountId === accountId &&
      state.activation === activation && canonical.kind === "ready" &&
      canonical.snapshot.account.state === "ready" &&
      canonical.snapshot.account.accountId === accountId;
  }

  function cancelFocus() {
    if (frame !== null) cancelAnimationFrame(frame);
    frame = null;
  }

  function dismiss(restore = false) {
    cancelFocus();
    if (id === null) return;
    const dismissed = id;
    const action = document.getElementById(`${dismissed}-title`)
      ?.closest('[data-scope="toast"][data-part="root"]')
      ?.querySelector<HTMLElement>('[data-part="action"]');
    const focused = restore && action !== undefined && document.activeElement === action;
    if (!focused) {
      id = null;
      toast.dismiss(dismissed);
      return;
    }
    // The store notification precedes the select's React commit. Keep the action alive through
    // that commit, and never override a focus choice the user made while the read finished.
    frame = requestAnimationFrame(() => {
      frame = null;
      if (current() && document.activeElement === action) {
        for (const owner of [...owners].reverse()) {
          const root = owner.root();
          if (root === null || !root.isConnected ||
            root.closest("[inert], [hidden], [aria-hidden='true'], [data-status='close']") !== null ||
            getComputedStyle(root).visibility !== "visible") continue;
          const select = root.querySelector<HTMLElement>('[role="combobox"]:not([disabled])');
          if (select === null || select.getAttribute("aria-disabled") === "true") continue;
          select.focus({ preventScroll: true });
          break;
        }
      }
      if (id === dismissed) id = null;
      toast.dismiss(dismissed);
    });
  }

  function retry() {
    if (!current() || scopedVoiceStore.getState().devicesStatus === "loading") return;
    void loadScopedVoiceDevices(scopedVoiceStore);
  }

  function elements(): HTMLElement[] {
    if (!current() || id === null) return [];
    const element = document.getElementById(`${id}-title`)
      ?.closest<HTMLElement>('[data-scope="toast"][data-part="root"]');
    return element === undefined || element === null ? [] : [element];
  }

  function refresh() {
    if (!current()) {
      dismiss();
      fingerprint = "";
      return;
    }
    const state = scopedVoiceStore.getState();
    const messages = owners.at(-1)!.messages();
    const next = JSON.stringify([state.devicesStatus, state.devicesErrorCode,
      messages.settings.voiceTitle, messages.voice.devicesLoading, messages.common.retry]);
    if (next === fingerprint) return;
    fingerprint = next;
    if (state.devicesStatus === "loading" && previousStatus !== "loading") suppressed = false;
    previousStatus = state.devicesStatus;
    if (state.devicesStatus === "ready" || state.devicesStatus === "idle") {
      dismiss(state.devicesStatus === "ready");
      return;
    }
    cancelFocus();
    const busy = state.devicesStatus === "loading";
    if (!busy && suppressed) return;
    if (busy && id === null) return;
    if (!busy && (state.devicesStatus !== "error" || state.devicesErrorCode === null)) return;
    const options: ToastOptions = {
      tone: busy ? "progress" : "danger",
      title: busy ? messages.voice.devicesLoading : messages.settings.voiceTitle,
      description: busy ? undefined : messages.scopedSpaces.errorMessage(state.devicesErrorCode!),
      duration: "persistent",
      owner: "voice-device-settings",
      dedupeKey: `voice-devices:${accountId}:${activation}`,
      action: { label: messages.common.retry, busy, onAction: retry },
      onDismiss: () => {
        id = null;
        suppressed = true;
        cancelFocus();
      },
    };
    if (id === null) id = toast.show(options);
    else toast.update(id, options);
  }

  const stop = scopedVoiceStore.subscribe(refresh);
  const stopCanonical = canonicalStore.subscribe(refresh);
  return { accountId, activation, owners, elements, refresh, dispose() {
    dismiss();
    disposed = true;
    stop();
    stopCanonical();
    owners.length = 0;
  } };
}

/** Only this scope's mounted notice; the popover may treat it as a related floating surface. */
export function scopedVoiceDeviceFeedbackElements(): HTMLElement[] {
  return activeGroup?.elements() ?? [];
}

export function useScopedVoiceDeviceFeedback(
  accountId: string | null,
  activation: number,
  root: RefObject<HTMLElement | null>,
): void {
  const { messages } = useI18n();
  const copy = useRef(messages);
  copy.current = messages;
  const held = useRef<FeedbackGroup | null>(null);
  useEffect(() => {
    if (accountId === null) return;
    if (activeGroup?.accountId !== accountId || activeGroup.activation !== activation) {
      activeGroup?.dispose();
      activeGroup = createGroup(accountId, activation);
    }
    const group = activeGroup;
    const owner = { root: () => root.current, messages: () => copy.current };
    group.owners.push(owner);
    held.current = group;
    group.refresh();
    return () => {
      held.current = null;
      const index = group.owners.indexOf(owner);
      if (index !== -1) group.owners.splice(index, 1);
      if (group.owners.length === 0) {
        group.dispose();
        if (activeGroup === group) activeGroup = null;
      } else group.refresh();
    };
  }, [accountId, activation, root]);
  useEffect(() => held.current?.refresh(), [messages]);
}
