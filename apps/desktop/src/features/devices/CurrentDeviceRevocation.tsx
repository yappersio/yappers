import { discardInbox } from "../../app/notifications/inboxStore";
import { useEffect, useRef } from "react";
import { useI18n } from "../../i18n/I18nProvider";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { toast } from "../../shared/ui/overlay/toast";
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
  return status?.revoked ? (
    <HubCallout data-device-revoked="" tone="warning" title={messages.devices.thisDeviceRevoked}>
      {messages.devices.thisDeviceRevokedDetail}
    </HubCallout>
  ) : null;
}
