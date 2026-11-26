// Settings > Storage's "Free up space" (UF-2): the store file's size, what the last startup
// compaction did, and a request that the next start runs one. The request changes nothing now;
// on desktop the person can restart at once, while a phone says the next start does it.
//
// The host refuses both commands while the app is locked (`app_locked`), and the app reports the
// compaction behind its own "optimising storage" startup phase.

import { relaunch } from "@tauri-apps/plugin-process";
import { useEffect, useRef, useState } from "react";

import { commandErrorCode } from "../../bridge/backend";
import {
  getStorageCompactionStatus,
  requestStorageCompaction,
  type StorageCompactionStatus,
} from "../../bridge/storageCompactionBridge";
import { formatBytes, formatDate } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { SettingsGroup, SettingsRow } from "./SettingsPage";

/** The last compaction or its absence, worded for the row's value. */
function lastResultText(
  status: StorageCompactionStatus,
  text: ReturnType<typeof useI18n>["messages"]["settings"],
  localeTag: string,
): string {
  switch (status.lastOutcome) {
    case null:
      return text.storageResultNever;
    case "started":
      return text.storageResultStarted;
    case "compacted":
      return text.storageResultCompacted(formatDate(status.lastCompactedAtMs, localeTag));
    case "too_large":
      return text.storageResultTooLarge;
    case "not_worth":
      return text.storageResultNotWorth;
  }
}

/** The storage group, given the status it last read. */
export function StorageCompactionView({
  status,
  errorCode,
  busy,
  onRequest,
  onRetry,
  onRestart,
}: {
  status: StorageCompactionStatus | null;
  /** The read's refusal while there is no status yet. */
  errorCode: string | null;
  busy: boolean;
  onRequest(): void;
  onRetry(): void;
  onRestart(): void;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.settings;
  const mobile = isMobileRuntime();
  return (
    <SettingsGroup title={text.storageTitle}>
      {status !== null && (
        <>
          <SettingsRow label={text.storageFile}>
            <span data-type="body">
              {formatBytes(status.fileBytes, localeTag, messages.common.units)}
            </span>
          </SettingsRow>
          <SettingsRow label={text.storageLastCleanup}>
            <span data-type="body">{lastResultText(status, text, localeTag)}</span>
          </SettingsRow>
        </>
      )}
      <SettingsRow
        label={text.storageFreeUp}
        description={status === null
          ? (errorCode === null ? undefined : text.error(errorCode))
          : status.requested
            ? text.storageCompactionQueued
            : text.storageFreeUpDetail}
      >
        {status === null ? (
          <HubButton
            size="sm"
            variant="secondary"
            state={Boolean(busy) ? "busy" : "idle"}
            disabled={busy || errorCode === null}
            onClick={onRetry}
          >
            {errorCode === null ? text.storageFreeUp : messages.common.retry}
          </HubButton>
        ) : status.requested ? (
          mobile ? (
            <HubButton size="sm" variant="secondary" disabled>{text.storageRequested}</HubButton>
          ) : (
            <HubButton size="sm" variant="secondary" state={Boolean(busy) ? "busy" : "idle"} onClick={onRestart}>
              {text.storageRestartNow}
            </HubButton>
          )
        ) : (
          <HubButton size="sm" variant="secondary" state={Boolean(busy) ? "busy" : "idle"} onClick={onRequest}>
            {text.storageFreeUp}
          </HubButton>
        )}
      </SettingsRow>
    </SettingsGroup>
  );
}

/** Reads the storage status, then lets the person schedule a compaction. */
export function StorageCompactionGroup() {
  const { messages } = useI18n();
  const text = messages.settings;
  const [status, setStatus] = useState<StorageCompactionStatus | null>(null);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const alive = useRef(true);

  async function readStatus() {
    try {
      const value = await getStorageCompactionStatus();
      if (!alive.current) return;
      setStatus(value);
      setErrorCode(null);
    } catch (error) {
      if (alive.current) setErrorCode(commandErrorCode(error));
    }
  }

  useEffect(() => {
    alive.current = true;
    void readStatus();
    return () => {
      alive.current = false;
    };
  }, []);

  async function request() {
    if (busy) return;
    setBusy(true);
    try {
      await requestStorageCompaction();
      if (!alive.current) return;
      setStatus((current) => current === null ? current : { ...current, requested: true });
      setErrorCode(null);
      // The size is the read's own; a failed refresh keeps the request, which is already saved.
      try {
        const value = await getStorageCompactionStatus();
        if (alive.current) setStatus(value);
      } catch {
        // The next visit reads it again.
      }
    } catch (error) {
      if (alive.current) toast.show({ tone: "danger", title: text.error(commandErrorCode(error)) });
    } finally {
      if (alive.current) setBusy(false);
    }
  }

  async function restart() {
    if (busy) return;
    setBusy(true);
    try {
      await relaunch();
    } catch {
      if (alive.current) toast.show({ tone: "danger", title: text.storageRestartFailed });
    } finally {
      if (alive.current) setBusy(false);
    }
  }

  return (
    <StorageCompactionView
      status={status}
      errorCode={errorCode}
      busy={busy}
      onRequest={() => void request()}
      onRetry={() => void readStatus()}
      onRestart={() => void restart()}
    />
  );
}
