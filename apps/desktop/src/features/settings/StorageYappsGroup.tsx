// Settings > Storage > Yapps: the Yapp data this device keeps, one row per Yapp (where it
// lives, when it was last opened here, about how much it takes), with "Delete data" per row and
// for every Yapp, and what the automatic cleanup freed. The host decides what a delete removes:
// local storage always, the shared state only where the chat can send it again. Every delete
// asks once.

import { Trash2 } from "lucide-react";
import { useState } from "react";

import {
  storageYappDelete,
  type StorageYapp,
  type YappCleanupSummary,
} from "../../bridge/storageBridge";
import { commandErrorCode } from "../../bridge/backend";
import { formatBytes, formatDate, formatDateTime } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { forgetYappSessions } from "../webxdc/webxdcStore";
import { WebxdcAppIcon } from "../webxdc/WebxdcCard";
import { SettingsGroup } from "./SettingsPage";

/** Local usage, including protected state and this instance's share of the app. */
export function yappRowBytes(yapp: StorageYapp): number {
  return yapp.bytes + yapp.bundleBytes;
}

/** Only a channel that we don't host can rebuild its shared state after a clear. */
function removableBytes(yapp: StorageYapp): number {
  return yapp.hosted || yapp.context !== "channel" ? yapp.webStorageBytes : yapp.bytes;
}

/** One row per instance with data, largest first. Several chats can run the same Yapp. */
export function sortStorageYapps(yapps: readonly StorageYapp[], localeTag: string): StorageYapp[] {
  const instances = new Map<string, StorageYapp>();
  for (const yapp of yapps) {
    if (yapp.bytes > 0 && !instances.has(yapp.instance)) instances.set(yapp.instance, yapp);
  }
  return [...instances.values()].sort((left, right) =>
    yappRowBytes(right) - yappRowBytes(left) || left.name.localeCompare(right.name, localeTag));
}

export function StorageYappsGroup({ yapps, cleanup, epoch, isCurrent, onChanged }: {
  yapps: readonly StorageYapp[];
  cleanup: YappCleanupSummary;
  /** The session epoch: a confirmation asked in another session is never answered here. */
  epoch: number;
  isCurrent: () => boolean;
  onChanged: () => Promise<void>;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.settings;
  const confirm = useConfirm();
  const [busy, setBusy] = useState(false);
  const size = (bytes: number) => formatBytes(bytes, localeTag, messages.common.units);
  const rows = sortStorageYapps(yapps, localeTag);
  const deletable = rows.filter((yapp) => removableBytes(yapp) > 0);
  const deletableBytes = deletable.reduce((sum, yapp) => sum + removableBytes(yapp), 0);

  async function remove(target: StorageYapp | "all") {
    if (busy || !isCurrent()) return;
    setBusy(true);
    try {
      const answer = await confirm(target === "all"
        ? {
          title: text.storageYappDeleteAllTitle,
          description: text.storageYappDeleteAllConfirm(deletable.length, size(deletableBytes)),
          confirmLabel: text.storageYappDeleteAll,
          tone: "danger",
          target: { key: `${epoch}:storage-yapps`, isCurrent, invalidatedMessage: text.storageChanged },
        }
        : {
          title: text.storageYappDeleteTitle(target.name),
          description: target.hosted || target.context !== "channel"
            ? text.storageYappDeleteKeptConfirm(size(target.webStorageBytes), target.hosted)
            : text.storageYappDeleteConfirm(size(target.bytes)),
          confirmLabel: text.storageYappDelete,
          tone: "danger",
          target: { key: `${epoch}:storage-yapp:${target.instance}`, isCurrent,
            invalidatedMessage: text.storageChanged },
        });
      if (answer.status !== "confirmed" || !isCurrent()) return;
      const instances = target === "all" ? deletable.map((row) => row.instance) : [target.instance];
      const result = await storageYappDelete({ instances });
      if (!isCurrent()) return;
      forgetYappSessions(instances);
      await onChanged();
      if (!isCurrent()) return;
      if (result.cleared === 0 && result.failed === 0) {
        toast.show({ tone: "warning", title: text.storageChanged });
        return;
      }
      toast.show({
        tone: result.failed > 0 ? "warning" : "positive",
        title: result.failed > 0
          ? text.storageYappDeleteResult(result.cleared, result.failed)
          : text.storageYappDeleted(size(result.freedBytes)),
      });
    } catch (error) {
      if (isCurrent()) toast.show({ tone: "danger", title: text.error(commandErrorCode(error)) });
    } finally {
      if (isCurrent()) setBusy(false);
    }
  }

  return (
    <>
      <SettingsGroup title={text.storageYappsTitle} description={text.storageYappsDescription}>
        {rows.length === 0
          ? <p className="storage-empty" data-type="caption">{text.storageYappsEmpty}</p>
          : <>
            {deletable.length > 0 && (
              <div className="storage-prune-actions">
                <HubButton size="sm" variant="secondary" icon={<Trash2 />}
                  disabled={busy} onClick={() => void remove("all")}>
                  {text.storageYappDeleteAll}
                </HubButton>
              </div>
            )}
            <ul className="storage-yapps" aria-label={text.storageYappsTitle}>
              {rows.map((yapp) => (
                <li className="storage-yapp" key={yapp.instance} data-instance={yapp.instance}>
                  <WebxdcAppIcon size="sm"
                    icon={{ kind: "instance", instance: yapp.instance, iconHash: yapp.iconHash }} />
                  <div className="storage-yapp-text">
                    <div className="storage-yapp-title">
                      <bdi data-type="row-title">{yapp.name}</bdi>
                      {yapp.hosted && (
                        <span className="storage-yapp-host" data-type="caption">{text.storageYappHosted}</span>
                      )}
                    </div>
                    <span data-type="caption">
                      {text.storageYappWhere[yapp.context](yapp.chat)}
                      {" · "}
                      {yapp.lastOpenedAtMs === null
                        ? text.storageYappNeverOpened
                        : text.storageYappOpened(formatDate(yapp.lastOpenedAtMs, localeTag))}
                    </span>
                    <span data-type="caption">
                      {text.storageYappSize(size(yappRowBytes(yapp)))}
                      {" · "}
                      {text.storageYappParts(size(yapp.stateBytes), size(yapp.webStorageBytes), size(yapp.bundleBytes))}
                    </span>
                    {removableBytes(yapp) === 0 && (
                      <span data-type="caption">{text.storageYappKept[yapp.context]}</span>
                    )}
                  </div>
                  {removableBytes(yapp) > 0 && (
                    <HubIconButton size="sm" icon={<Trash2 aria-hidden="true" />}
                      label={text.storageYappDeleteLabel(yapp.name)}
                      disabled={busy} onClick={() => void remove(yapp)} />
                  )}
                </li>
              ))}
            </ul>
          </>}
      </SettingsGroup>
      <SettingsGroup title={text.storageYappAutoTitle} description={text.storageYappAuto}>
        <p className="storage-empty" data-type="caption">
          {cleanup.lastPassAtMs === null
            ? text.storageYappAutoPending
            : cleanup.freedBytes === 0
              ? text.storageYappAutoNone(formatDateTime(cleanup.lastPassAtMs, localeTag))
              : text.storageYappAutoFreed(size(cleanup.freedBytes), cleanup.cleaned,
                formatDateTime(cleanup.lastPassAtMs, localeTag))}
        </p>
      </SettingsGroup>
    </>
  );
}
