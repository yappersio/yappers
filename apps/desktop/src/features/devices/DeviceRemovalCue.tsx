import { LoaderCircle, TriangleAlert, Upload } from "lucide-react";

import type { DeviceSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";

/** #180: where a background device removal stands, on the device's own row. */
export function DeviceRemovalCue({
  removal,
}: {
  removal: NonNullable<DeviceSnapshot["removal"]>;
}) {
  const { messages } = useI18n();
  const Icon =
    removal === "removing"
      ? LoaderCircle
      : removal === "publishing"
        ? Upload
        : TriangleAlert;
  return (
    <span className="device-removal-cue" data-device-removal={removal} data-type="caption">
      <Icon aria-hidden="true" size={15} />
      {messages.devices.removal(removal)}
    </span>
  );
}
