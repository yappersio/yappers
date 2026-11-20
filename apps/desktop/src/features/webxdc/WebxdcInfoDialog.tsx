// App info (note 33, S4): the app's name, version and size, where it came from (a file sent in
// the chat, or the signed catalog entry this device verified), what it stored here, and "Remove
// from this chat", which deletes the instance on this device after a confirmation.

import { Trash2 } from "lucide-react";

import { webxdcRemoveInstance } from "../../bridge/webxdcBridge";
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
import { closeWebxdcRunner } from "./webxdcRunner";
import { closeWebxdcInfo, refreshWebxdcInstances, useWebxdcStore } from "./webxdcStore";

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
  const instance = useWebxdcStore((state) =>
    state.info === null ? undefined : state.instances.get(state.info.chat.peerAccountId)?.find((item) => item.instance === state.info!.instance)
      ?? (state.runner?.instance.instance === state.info.instance ? state.runner.instance : undefined));
  if (info === null || instance === undefined) return null;
  const name = webxdcDisplayName(instance);
  const source = catalogSourceOf(instance.instance);
  const bytes = (value: number) => formatBytes(value, localeTag, messages.common.units);
  const addedBy = instance.createdBy === accountId ? selfName : info.chat.name;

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
    await refreshWebxdcInstances(info!.chat.peerAccountId);
    toast.show({ tone: "positive", title: text.toastRemoved });
  }

  return (
    <HubDialog open onClose={closeWebxdcInfo} size="sm" title={text.infoTitle} closeLabel={messages.common.close}
      footer={
        <HubButton variant="danger" icon={<Trash2 aria-hidden="true" />} onClick={() => void remove()}>
          {text.infoRemove}
        </HubButton>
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
          {text.infoUpdatesValue(formatNumber(instance.storedUpdates, localeTag, 0), bytes(instance.storedBytes))}
        </Row>
      </dl>
    </HubDialog>
  );
}
