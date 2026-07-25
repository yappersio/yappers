import { ChevronRight, Laptop } from "lucide-react";

import type { DeviceSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import type { DeviceTarget } from "./deviceModel";
import { orderedDevices } from "./deviceModel";
import { DeviceStateCue } from "./DeviceStateCue";

export function DeviceLedger({
  devices,
  onSelect,
}: {
  devices: readonly DeviceSnapshot[];
  onSelect(target: DeviceTarget): void;
}) {
  const { messages } = useI18n();
  const ordered = orderedDevices(devices);
  return (
    <section className="device-ledger" aria-labelledby="device-ledger-title">
      <div className="device-section-heading">
        <div>
          <h2 id="device-ledger-title">{messages.devices.ledgerTitle}</h2>
          <p className="hub-visually-hidden">
            {messages.devices.ledgerDescription}
          </p>
        </div>
      </div>
      <ol className="device-ledger-list">
        {ordered.map((device) => {
          const name = device.isLocal
            ? messages.devices.localDevice
            : messages.devices.deviceName(shortId(device.deviceId));
          return (
            <li key={`${device.deviceId}:${device.deviceGeneration}`}>
              <button
                type="button"
                data-focus-origin="device-trigger"
                data-focus-target={`device:${device.deviceId}:${device.deviceGeneration}`}
                onClick={() =>
                  onSelect({
                    deviceId: device.deviceId,
                    deviceGeneration: device.deviceGeneration,
                  })
                }
                aria-label={messages.devices.openDetails(
                  name,
                  device.deviceGeneration,
                )}
              >
                <span className="device-ledger-icon" aria-hidden="true">
                  <Laptop size={18} />
                </span>
                <span className="device-ledger-identity">
                  <strong>{name}</strong>
                  <small>
                    {messages.common.generation(device.deviceGeneration)}
                  </small>
                </span>
                <DeviceStateCue status={device.status} />
                <span className="device-ledger-endpoint">
                  {device.irohEndpointId === null
                    ? messages.devices.endpointUnavailable
                    : messages.devices.endpointAvailable}
                </span>
                <ChevronRight aria-hidden="true" size={17} />
              </button>
            </li>
          );
        })}
      </ol>
    </section>
  );
}
