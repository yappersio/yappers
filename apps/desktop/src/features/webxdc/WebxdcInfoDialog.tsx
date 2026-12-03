// App info (note 33, S4): the app's name, version and size, where it came from (a file sent in
// the chat, or the signed catalog entry this device verified), what it stored here, its reminders
// switch when it asks for them (2026-11-29), and "Remove from this chat", which deletes the
// instance on this device after a confirmation.

import { Archive, Trash2 } from "lucide-react";

import { webxdcCompactRoom, webxdcRemoveInstance } from "../../bridge/webxdcBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { formatBytes, formatNumber } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { catalogSourceOf, forgetCatalogSource } from "./catalogSources";
import { webxdcDisplayName } from "./WebxdcCard";
import { WebxdcPermissionSwitch } from "./WebxdcPermissionSwitch";
import { SaveYappButton } from "./SaveYappAction";
import { closeWebxdcRunner } from "./webxdcRunner";
import { closeWebxdcInfo, refreshWebxdcChat, useWebxdcStore, webxdcInfoInstance } from "./webxdcStore";

function Row({ label, children, numeric = false }: { label: string; children: string; numeric?: boolean }) {
  return (
    <div data-scope="message-info" data-part="row" className="hub-has-scope hub-scope-message-info hub-has-part hub-part-row">
      <dt>{label}</dt>
      <dd data-numeric={numeric ? "" : undefined}>{children}</dd>
    </div>
  );
}

export function WebxdcInfoDialog({ accountId, selfName }: { accountId: string; selfName: string }) {
  const { messages, locale, localeTag } = useI18n();
  const text = messages.webxdc;
  const confirm = useConfirm();
  const info = useWebxdcStore((state) => state.info);
  const instance = useWebxdcStore(webxdcInfoInstance);
  if (info === null || instance === undefined) return null;
  const name = webxdcDisplayName(instance);
  const source = catalogSourceOf(instance.instance);
  const bytes = (value: number) => formatBytes(value, localeTag, messages.common.units);
  const addedBy = instance.createdBy === accountId ? selfName : info.addedBy;

  async function remove() {
    const result = await confirm({
      title: text.removeTitle(name),
      titleWrap: true,
      description: text.removeText,
      confirmLabel: text.removeConfirm,
      tone: "danger",
      action: async () => {
        try {
          await webxdcRemoveInstance(instance!.instance);
          return { ok: true };
        } catch (error) {
          return { ok: false, message: commandErrorMessage(locale, commandErrorCode(error)) };
        }
      },
    });
    if (result.status !== "confirmed") return;
    forgetCatalogSource(instance!.instance);
    closeWebxdcInfo();
    await closeWebxdcRunner();
    await refreshWebxdcChat(info!.chat, instance!);
    toast.show({ tone: "positive", title: text.toastRemoved });
  }

  // Yapps compaction (review 6.1 C): the open app room Yapp's exported state starts the room's
  // next epoch. Changes not yet here are not carried, so it asks first.
  async function compact() {
    const result = await confirm({
      title: text.compactTitle,
      titleWrap: true,
      description: text.compactText,
      confirmLabel: text.compactConfirm,
      action: async () => {
        try {
          await webxdcCompactRoom(instance!.instance);
          return { ok: true };
        } catch (error) {
          return { ok: false, message: commandErrorMessage(locale, commandErrorCode(error)) };
        }
      },
    });
    if (result.status !== "confirmed") return;
    closeWebxdcInfo();
    toast.show({ tone: "positive", title: text.toastCompacted });
  }

  return (
    <HubDialog open onClose={closeWebxdcInfo} size="sm" title={text.infoTitle} closeLabel={messages.common.close}
      footer={
        // An app room's app follows its pin (S6): it is changed there, never removed from one device.
        <>
          <SaveYappButton instance={instance} />
          {info.chat.kind === "room" ? (
            <HubButton variant="secondary" icon={<Archive aria-hidden="true" />} onClick={() => void compact()}>
              {text.compactAction}
            </HubButton>
          ) : (
            <HubButton variant="danger" icon={<Trash2 aria-hidden="true" />} onClick={() => void remove()}>
              {text.infoRemove}
            </HubButton>
          )}
        </>
      }
    >
      <dl data-scope="message-info" data-part="list" data-webxdc="" className="hub-has-scope hub-scope-message-info hub-has-part hub-part-list">
        <Row label={text.infoName}>{name}</Row>
        {source !== null && <Row label={text.infoVersion} numeric>{source.version}</Row>}
        <Row label={text.infoSize} numeric>{bytes(instance.bundleBytes)}</Row>
        <Row label={text.infoAddedBy}>{addedBy}</Row>
        <Row label={text.infoSource}>{source === null ? text.infoSourceFile : `${text.infoSourceCatalog} · ${source.appId}`}</Row>
        {source !== null && <Row label={text.infoSigned} numeric>{source.keyFingerprint}</Row>}
        {source !== null && <Row label={text.infoChecksum} numeric>{source.sha256}</Row>}
        <Row label={text.infoUpdates} numeric>
          {formatNumber(instance.lastSerial, localeTag, 0)}
        </Row>
      </dl>
      <WebxdcPermissionSwitch instance={instance.instance} bundleHash={instance.bundleHash} />
    </HubDialog>
  );
}
