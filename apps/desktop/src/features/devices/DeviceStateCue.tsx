import { Ban, CircleOff, TriangleAlert } from "lucide-react";
import { SuccessIcon } from "../../shared/ui/icons/HubIcons";

import type { DeviceSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";

export function DeviceStateCue({
  status,
}: {
  status: DeviceSnapshot["status"];
}) {
  const { messages } = useI18n();
  const Icon =
    status === "active"
      ? SuccessIcon
      : status === "inactive"
        ? CircleOff
        : status === "conflict"
          ? TriangleAlert
          : Ban;
  return (
    <span className="device-state-cue" data-device-state={status}>
      <Icon aria-hidden="true" size={15} />
      {messages.devices.status(status)}
    </span>
  );
}
