import type { DeviceSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { DeviceRemovalCue } from "./DeviceRemovalCue";
import { deviceDisplayName, type DeviceTarget } from "./deviceModel";

/**
 * #180 on a phone: the Devices page shows a map, not the desktop ledger, so the devices whose
 * removal is running (or failed) get one row each above it; a row opens the inspector, where a
 * failed removal offers Retry.
 */
export function DeviceRemovalNotice({
  devices,
  onSelect,
}: {
  devices: readonly DeviceSnapshot[];
  onSelect(target: DeviceTarget): void;
}) {
  const { messages } = useI18n();
  const removals = devices.filter((device) =>
    device.removal !== undefined && device.removal !== null) as (DeviceSnapshot & {
      removal: NonNullable<DeviceSnapshot["removal"]>;
    })[];
  if (removals.length === 0) return null;
  return (
    <section className="device-removal-notice" aria-label={messages.devices.removalTitle}>
      {removals.map((device) => {
        const name = deviceDisplayName(device, devices, messages.devices);
        return (
          <button
            type="button"
            key={`${device.deviceId}:${device.deviceGeneration}`}
            onClick={() =>
              onSelect({ deviceId: device.deviceId, deviceGeneration: device.deviceGeneration })
            }
            aria-label={`${messages.devices.openDetails(name)} ${messages.devices.removal(device.removal)}`}
          >
            <strong data-user-text="">{name}</strong>
            <DeviceRemovalCue removal={device.removal} />
          </button>
        );
      })}
    </section>
  );
}
