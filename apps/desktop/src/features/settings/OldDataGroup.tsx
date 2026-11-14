// Settings > Storage's "Old data" (design: data-recovery-mode.md, sections 2 and 7): every folder a
// move or a fresh start left aside, with its size, date and what it still holds. Recover reopens the
// one job for the folder the host still points at; Delete is destructive and asks for the folder's
// exact name first, because the host destroys its keys before it removes it.

import { useEffect, useRef, useState } from "react";

import { commandErrorCode } from "../../bridge/commandErrors";
import {
  deleteOldData,
  listOldData,
  salvageStatus,
  type OldData,
  type SalvageStatus,
} from "../../bridge/salvageBridge";
import { formatBytes, formatDate } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { openSalvageFlow } from "../recovery/SalvageFlow";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import type { ConfirmActionResult } from "../../shared/ui/overlay/confirmQueue";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { SettingsGroup, SettingsRow } from "./SettingsPage";

/** One folder's contents as the row says them. */
export function oldDataContents(
  row: Pick<OldData, "hasDatabase" | "hasVault">,
  text: ReturnType<typeof useI18n>["messages"]["settings"],
): string {
  const parts: string[] = [];
  if (row.hasDatabase) parts.push(text.oldDataDatabase);
  if (row.hasVault) parts.push(text.oldDataVault);
  return parts.length === 0 ? text.oldDataContainsNone : text.oldDataContains(parts);
}

/** Whether this row is the folder the recovery job still points at. */
export function oldDataRecoverable(
  row: OldData,
  salvage: SalvageStatus | null,
): boolean {
  return (
    salvage !== null &&
    salvage.source === row.path &&
    salvage.state !== "completed" &&
    salvage.state !== "unavailable"
  );
}

export function OldDataView({
  rows,
  salvage,
  loading,
  errorCode,
  busyPath,
  onRetry,
  onRecover,
  onDelete,
}: {
  rows: OldData[] | null;
  salvage: SalvageStatus | null;
  loading: boolean;
  errorCode: string | null;
  /** The folder whose deletion runs now. */
  busyPath: string | null;
  onRetry(): void;
  onRecover(row: OldData): void;
  onDelete(row: OldData): void;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.settings;
  if (loading && rows === null) {
    return (
      <SettingsGroup title={text.oldDataTitle}>
        <p role="status" data-scope="settings-page" data-part="loading"
          className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-loading"
        >
          <HubSpinner size={16} />
          {messages.common.loading}
        </p>
      </SettingsGroup>
    );
  }
  if (errorCode !== null && rows === null) {
    return (
      <SettingsGroup title={text.oldDataTitle}>
        <HubCallout
          tone="danger"
          role="alert"
          actions={<HubButton type="button" variant="secondary" size="sm" onClick={onRetry}>{messages.common.retry}</HubButton>}
        >
          {text.oldDataLoadFailed}
        </HubCallout>
      </SettingsGroup>
    );
  }
  if (rows === null || rows.length === 0) return null;
  const reminderAt = salvage?.reminderAtMs ?? null;
  const sourcePresent =
    salvage !== null &&
    salvage.source !== null &&
    rows.some((row) => row.path === salvage.source);
  const reminderDue = sourcePresent && reminderAt !== null && Date.now() >= reminderAt;
  return (
    <SettingsGroup title={text.oldDataTitle} description={text.oldDataDescription}>
      {reminderDue && salvage !== null ? (
        <p
          data-scope="old-data"
          data-part="reminder"
          data-type="caption"
          className="hub-has-scope hub-scope-old-data hub-has-part hub-part-reminder"
        >
          {text.oldDataReminder}
        </p>
      ) : null}
      {rows.map((row) => {
        const recoverable = oldDataRecoverable(row, salvage);
        const state = salvage?.source === row.path
          ? salvage.state === "completed"
            ? text.oldDataRecovered
            : text.oldDataFound
          : null;
        const description = [
          state,
          text.oldDataKept(formatDate(row.modifiedMs, localeTag)),
          oldDataContents(row, text),
          formatBytes(row.bytes, localeTag, messages.common.units),
        ]
          .filter((part): part is string => part !== null)
          .join(" · ");
        return (
          <SettingsRow
            key={row.path}
            wide
            label={<span data-user-text="" dir="auto">{row.name}</span>}
            description={description}
          >
            <div data-scope="old-data" data-part="actions"
              className="hub-has-scope hub-scope-old-data hub-has-part hub-part-actions"
            >
              {recoverable ? (
                <HubButton type="button" variant="secondary" size="sm" onClick={() => onRecover(row)}>
                  {text.oldDataRecover}
                </HubButton>
              ) : null}
              <HubButton
                type="button"
                variant="danger"
                size="sm"
                busy={busyPath === row.path}
                disabled={busyPath !== null}
                onClick={() => onDelete(row)}
              >
                {text.oldDataDelete}
              </HubButton>
            </div>
          </SettingsRow>
        );
      })}
    </SettingsGroup>
  );
}

/** Reads the folders and the job's reminder, then lets each row recover or delete. */
export function OldDataGroup() {
  const { messages } = useI18n();
  const text = messages.settings;
  const confirm = useConfirm();
  const [rows, setRows] = useState<OldData[] | null>(null);
  const [salvage, setSalvage] = useState<SalvageStatus | null>(null);
  const [loading, setLoading] = useState(true);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [busyPath, setBusyPath] = useState<string | null>(null);
  const alive = useRef(true);

  async function load() {
    setLoading(true);
    try {
      const [list, status] = await Promise.all([listOldData(), salvageStatus()]);
      if (!alive.current) return;
      setRows(list);
      setSalvage(status);
      setErrorCode(null);
    } catch (error) {
      if (!alive.current) return;
      setErrorCode(commandErrorCode(error));
    } finally {
      if (alive.current) setLoading(false);
    }
  }

  useEffect(() => {
    alive.current = true;
    void load();
    return () => {
      alive.current = false;
    };
  }, []);

  function remove(row: OldData) {
    void confirm({
      title: text.oldDataDeleteTitle(row.name),
      description: text.oldDataDeleteDescription,
      confirmLabel: text.oldDataDeleteConfirm,
      tone: "danger",
      typeToConfirm: {
        expected: row.name,
        prompt: text.oldDataDeletePrompt(row.name),
      },
      action: async (): Promise<ConfirmActionResult<void>> => {
        setBusyPath(row.path);
        try {
          await deleteOldData(row.path);
          if (alive.current) {
            toast.show({ tone: "positive", title: text.oldDataDeleted });
            await load();
          }
          return { ok: true };
        } catch (error) {
          return { ok: false, message: text.oldDataDeleteFailed(commandErrorCode(error)) };
        } finally {
          if (alive.current) setBusyPath(null);
        }
      },
    });
  }

  return (
    <OldDataView
      rows={rows}
      salvage={salvage}
      loading={loading}
      errorCode={errorCode}
      busyPath={busyPath}
      onRetry={() => void load()}
      onRecover={() => openSalvageFlow()}
      onDelete={remove}
    />
  );
}
