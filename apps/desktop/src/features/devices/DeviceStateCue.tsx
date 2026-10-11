import { Ban, CircleOff, KeyRound, TriangleAlert, Unplug } from "lucide-react";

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
      ? KeyRound
      : status === "inactive" || status === "pending"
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

/** SW-17: a device that never finished pairing (`DeviceSnapshot.neverConnected`). */
export function DeviceNeverConnectedCue({ device }: { device: Pick<DeviceSnapshot, "neverConnected"> }) {
  const { messages } = useI18n();
  if (device.neverConnected !== true) return null;
  return (
    <span className="device-state-cue" data-device-state="never-connected">
      <Unplug aria-hidden="true" size={15} />
      {messages.devices.neverConnected}
    </span>
  );
}
