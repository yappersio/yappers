import { discardInbox } from "../../app/notifications/inboxStore";
import { useEffect, useRef, useState } from "react";
import { commandErrorCode } from "../../bridge/commandErrors";
import { resetRevokedDevice } from "../../bridge/deviceRevocationBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { deviceRevocationState, useDeviceRevocation } from "./deviceRevocationState";
export function CurrentDeviceRevocationOwner() {
  const { messages } = useI18n();
  const latest = useRef(messages);
  latest.current = messages;
  useEffect(() => {
    deviceRevocationState.start((status) => {
      void discardInbox(status.accountId).catch(() => {});
      void toast.show({
        tone: "warning",
        title: latest.current.devices.thisDeviceRevoked,
        description: latest.current.devices.thisDeviceRevokedDetail,
        dedupeKey: `local-device-revoked:${status.accountId}:${status.localDeviceId}:${status.localDeviceGeneration}:${status.sessionId}`,
      });
    });
    const refresh = () => {
      if (document.visibilityState !== "hidden") void deviceRevocationState.refresh();
    };
    document.addEventListener("visibilitychange", refresh);
    window.addEventListener("focus", refresh);
    return () => {
      document.removeEventListener("visibilitychange", refresh);
      window.removeEventListener("focus", refresh);
      deviceRevocationState.stop();
    };
  }, []);
  return null;
}
export function CurrentDeviceRevocationNotice() {
  const status = useDeviceRevocation(),
    { messages } = useI18n();
  const text = messages.devices;
  const confirm = useConfirm();
  const [resetting, setResetting] = useState(false);
  if (!status?.revoked) return null;
  const accountId = status.accountId;
  async function reset() {
    const answer = await confirm({
      title: text.setUpAgainTitle,
      description: text.setUpAgainDetail,
      confirmLabel: text.setUpAgainConfirm,
      cancelLabel: messages.common.cancel,
      tone: "danger",
      initialFocus: "cancel",
    });
    if (answer.status !== "confirmed") return;
    setResetting(true);
    try {
      // The account and device ids repeat in the new life, so the device inbox (notifications,
      // unread state) is cleared before the host moves the old data aside.
      await discardInbox(accountId).catch(() => {});
      await resetRevokedDevice();
    } catch (error) {
      setResetting(false);
      toast.show({
        tone: "danger",
        title: text.error(commandErrorCode(error)),
        dedupeKey: "device-reset-failed",
      });
    }
  }
  return (
    <HubCallout
      data-device-revoked=""
      tone="warning"
      title={text.thisDeviceRevoked}
      actions={
        <HubButton
          type="button"
          variant="secondary"
          state={Boolean(resetting) ? "busy" : "idle"}
          disabled={resetting}
          onClick={() => void reset()}
        >
          {text.setUpAgain}
        </HubButton>
      }
    >
      {text.thisDeviceRevokedDetail}
    </HubCallout>
  );
}
