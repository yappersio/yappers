import { useEffect, useState } from "react";

import { commandErrorCode } from "../../bridge/commandErrors";
import { getReceiptSettings, setReceiptSettings } from "../../bridge/receiptSettingsBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { AlertIcon } from "../../shared/ui/icons/HubIcons";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { SettingsGroup, SettingsResult } from "./SettingsPage";

/**
 * This account's read receipts, in Settings > Privacy. Signal and WhatsApp default them on;
 * off means this device neither sends nor displays receipt evidence. The backend keeps the
 * choice in the mailbox's own preference row, so owed work cannot bypass a later change.
 */
export function SettingsReceiptsGroup() {
  const { messages } = useI18n();
  const text = messages.settings;
  const [readReceipts, setReadReceipts] = useState<boolean | null>(null);
  const [pending, setPending] = useState<boolean | null>(null);
  const [loadFailed, setLoadFailed] = useState(false);
  const [saveFailed, setSaveFailed] = useState(false);

  async function load() {
    setLoadFailed(false);
    try {
      setReadReceipts((await getReceiptSettings()).readReceipts);
    } catch {
      setLoadFailed(true);
    }
  }

  useEffect(() => {
    void load();
  }, []);

  async function change(next: boolean) {
    if (pending !== null) return;
    setPending(next);
    setSaveFailed(false);
    try {
      const saved = await setReceiptSettings(next);
      setReadReceipts(saved.readReceipts);
    } catch (error) {
      setSaveFailed(true);
      setLoadFailed(commandErrorCode(error) === "receipt_settings_unavailable");
    } finally {
      setPending(null);
    }
  }

  const shown = pending ?? readReceipts;

  return (
    <>
      <SettingsGroup title={text.receiptsTitle} description={text.receiptsDescription}>
        {shown === null && !loadFailed && (
          <HubLoading size="inline" label={messages.common.loading} />
        )}
        {loadFailed && (
          <SettingsResult tone="error" icon={<AlertIcon aria-hidden="true" size={17} />}>
            <strong>{text.receiptsLoadFailed}</strong>
            <HubButton variant="secondary" size="sm" onClick={() => void load()}>
              {messages.common.retry}
            </HubButton>
          </SettingsResult>
        )}
        {shown !== null && (
          <HubSwitch
            checked={shown}
            busy={pending !== null}
            label={text.readReceipts}
            description={text.readReceiptsDescription}
            onCheckedChange={(next) => void change(next)}
          />
        )}
        {saveFailed && (
          <SettingsResult tone="error" icon={<AlertIcon aria-hidden="true" size={17} />}>
            <strong>{text.receiptsSaveFailed}</strong>
          </SettingsResult>
        )}
      </SettingsGroup>
    </>
  );
}
