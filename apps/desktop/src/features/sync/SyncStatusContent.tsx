// The sync status rows shared by the desktop popover and the phone sheet.
// Each row is content-free: a count, a device name or a time, never a message
// or a Space name. The Files row opens the existing Downloads view.
import { useMemo, type ReactNode } from "react";

import type { SyncStatus } from "../../bridge/syncStatusBridge";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { openDownloadsWindow } from "../downloads/downloadsWindowStore";
import { lastSeenAgo } from "../../shared/presence/personPresence";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubProgress } from "../../shared/ui/primitive/HubProgress";
import { withUserText } from "../../shared/ui/primitive/withUserText";
import { syncStatusRows, type SyncStatusRow } from "./syncStatusModel";

/** "2 minutes ago" in this locale, or the caller's "now" wording. */
function agoText(
  atMs: number,
  nowMs: number,
  localeTag: string,
  format: (ago: string) => string,
  now: string,
): string {
  const ago = lastSeenAgo(nowMs, atMs);
  if (ago === "now") return now;
  return format(new Intl.RelativeTimeFormat(localeTag, { numeric: "auto", style: "short" })
    .format(-ago.value, ago.unit));
}

function fileSummary(
  row: Extract<SyncStatusRow, { kind: "files" }>,
  number: Intl.NumberFormat,
  text: MessageCatalog["syncStatus"],
): string {
  const percent = row.fraction === null ? null : text.files.percent(number.format(Math.round(row.fraction * 100)));
  if (row.uploads > 0 && row.downloads > 0) {
    return percent === null
      ? text.files.summaryPlain(number.format(row.uploads), number.format(row.downloads))
      : text.files.summary(number.format(row.uploads), number.format(row.downloads), percent);
  }
  if (row.uploads > 0) {
    return percent === null
      ? text.files.uploadingPlain(number.format(row.uploads))
      : text.files.uploading(number.format(row.uploads), percent);
  }
  return percent === null
    ? text.files.downloadingPlain(number.format(row.downloads))
    : text.files.downloading(number.format(row.downloads), percent);
}

export function SyncStatusContent({ status, onClose }: {
  status: SyncStatus;
  onClose(): void;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.syncStatus;
  const now = Date.now();
  const number = useMemo(() => new Intl.NumberFormat(localeTag), [localeTag]);
  const rows = syncStatusRows(status);
  return (
    <div data-scope="sync-status" data-part="root"
      className="hub-has-scope hub-scope-sync-status hub-has-part hub-part-root">
      <ul data-scope="sync-status" data-part="rows" role="list"
        className="hub-has-scope hub-scope-sync-status hub-has-part hub-part-rows">
        {rows.map((row) => <SyncStatusRowView key={row.kind} row={row} number={number}
          now={now} localeTag={localeTag} onClose={onClose} />)}
      </ul>
    </div>
  );
}

function SyncStatusRowView({ row, number, now, localeTag, onClose }: {
  row: SyncStatusRow;
  number: Intl.NumberFormat;
  now: number;
  localeTag: string;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.syncStatus;
  switch (row.kind) {
    case "connection":
      return <Row kind={row.kind} tone={row.mode === "offline" ? "attention" : "online"}>
        <span data-scope="sync-status" data-part="text" data-type="body"
          className="hub-has-scope hub-scope-sync-status hub-has-part hub-part-text">
          {row.mode === "offline" ? text.connection.offline
            : row.mode === "online_servers" ? text.connection.onlineServers
              : text.connection.onlineDirect}
        </span>
      </Row>;
    case "devices":
      return <Row kind={row.kind} tone={row.syncingWith === null ? "online" : "active"}>
        <span data-scope="sync-status" data-part="text" data-type="body"
          className="hub-has-scope hub-scope-sync-status hub-has-part hub-part-text">
          {row.syncingWith === null
            ? text.devices.upToDate(number.format(row.total))
            : withUserText(text.devices.syncingWith(row.syncingWith), row.syncingWith)}
        </span>
      </Row>;
    case "spaces":
      return <Row kind={row.kind} tone={row.catchingUp > 0 ? "active" : "online"}>
        <span data-scope="sync-status" data-part="text" data-type="body"
          className="hub-has-scope hub-scope-sync-status hub-has-part hub-part-text">
          {row.catchingUp > 0
            ? text.spaces.catchingUp(number.format(row.catchingUp))
            : text.spaces.upToDate(number.format(row.total))}
        </span>
        {row.catchingUp > 0 && row.recordsToFetch !== null && (
          <span data-scope="sync-status" data-part="meta" data-type="caption"
            className="hub-has-scope hub-scope-sync-status hub-has-part hub-part-meta">
            {text.spaces.records(number.format(row.recordsToFetch))}
          </span>
        )}
      </Row>;
    case "messages":
      return <Row kind={row.kind} tone={row.waiting > 0 ? "active" : "online"}>
        <span data-scope="sync-status" data-part="text" data-type="body"
          className="hub-has-scope hub-scope-sync-status hub-has-part hub-part-text">
          {row.waiting > 0 ? text.messages.waiting(number.format(row.waiting)) : text.messages.noneWaiting}
        </span>
        {row.checkedAtMs !== null && (
          <span data-scope="sync-status" data-part="meta" data-type="caption"
            className="hub-has-scope hub-scope-sync-status hub-has-part hub-part-meta">
            {agoText(row.checkedAtMs, now, localeTag, text.messages.checked, text.messages.checkedNow)}
          </span>
        )}
      </Row>;
    case "files":
      return <Row kind={row.kind} tone="active" stacked>
        <span data-scope="sync-status" data-part="text" data-type="body"
          className="hub-has-scope hub-scope-sync-status hub-has-part hub-part-text">
          {fileSummary(row, number, text)}
        </span>
        <HubProgress value={row.fraction ?? undefined} label={text.files.progressLabel}
          valueText={row.fraction === null ? undefined
            : text.files.percent(number.format(Math.round(row.fraction * 100)))} />
        <HubButton type="button" variant="ghost" size="sm" onClick={() => {
          onClose();
          openDownloadsWindow();
        }}>
          {text.files.openDownloads}
        </HubButton>
      </Row>;
    case "backup":
      return <Row kind={row.kind} tone="online">
        <span data-scope="sync-status" data-part="text" data-type="body"
          className="hub-has-scope hub-scope-sync-status hub-has-part hub-part-text">
          {row.lastBackupAtMs === null
            ? text.backup.never
            : agoText(row.lastBackupAtMs, now, localeTag, text.backup.lastBackup, text.backup.lastBackupNow)}
        </span>
        {row.holdingFor > 0 && (
          <span data-scope="sync-status" data-part="meta" data-type="caption"
            className="hub-has-scope hub-scope-sync-status hub-has-part hub-part-meta">
            {text.backup.holding(number.format(row.holdingFor))}
          </span>
        )}
      </Row>;
    case "call":
      return <Row kind={row.kind} tone="active">
        <span data-scope="sync-status" data-part="text" data-type="body"
          className="hub-has-scope hub-scope-sync-status hub-has-part hub-part-text">
          {text.call.inCall(number.format(row.people))}
        </span>
      </Row>;
  }
}

function Row({ kind, tone, stacked = false, children }: {
  kind: SyncStatusRow["kind"];
  tone: "online" | "active" | "attention";
  stacked?: boolean;
  children: ReactNode;
}) {
  return (
    <li data-scope="sync-status" data-part="row" data-kind={kind} data-tone={tone}
      data-stacked={stacked ? "" : undefined}
      className="hub-has-scope hub-scope-sync-status hub-has-part hub-part-row">
      <span data-scope="sync-status" data-part="mark" aria-hidden="true"
        className="hub-has-scope hub-scope-sync-status hub-has-part hub-part-mark" />
      <div data-scope="sync-status" data-part="content"
        className="hub-has-scope hub-scope-sync-status hub-has-part hub-part-content">
        {children}
      </div>
    </li>
  );
}
