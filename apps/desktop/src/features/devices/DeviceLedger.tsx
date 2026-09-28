import { ChevronRight, Laptop } from "lucide-react";

import type { DeviceSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { DeviceStateCue } from "./DeviceStateCue";
import { orderedDevices, type DeviceTarget } from "./deviceModel";

/**
 * The device ledger (design-system 10.15, N): every device generation as a
 * row (icon, name, generation, state cue, "This device", endpoint
 * availability, chevron). A row's own anatomy matches `HubListRow`
 * (`data-scope="list-row"`, design-system 6.36) so it shares the shell's row
 * skin, but stays a real `<button>` -- one selection trigger per row, not a
 * navigation link -- so it needs no extra keyboard wiring.
 */
export function DeviceLedger({
  devices,
  selected,
  onSelect,
}: {
  devices: readonly DeviceSnapshot[];
  selected: DeviceTarget | null;
  onSelect(target: DeviceTarget): void;
}) {
  const { messages } = useI18n();
  const ordered = orderedDevices(devices);
  return (
    <section className="device-ledger" aria-labelledby="device-ledger-title">
      <div className="device-section-heading">
        <div>
          <h2 id="device-ledger-title" data-type="section-label">
            {messages.devices.ledgerTitle}
          </h2>
          <p className="hub-visually-hidden">{messages.devices.ledgerDescription}</p>
        </div>
      </div>
      <ol className="device-ledger-list">
        {ordered.map((device) => {
          const name = device.isLocal
            ? messages.devices.localDevice
            : messages.devices.deviceName(shortId(device.deviceId));
          const isSelected =
            selected !== null &&
            selected.deviceId === device.deviceId &&
            selected.deviceGeneration === device.deviceGeneration;
          return (
            <li key={`${device.deviceId}:${device.deviceGeneration}`}>
              <button
                type="button"
                data-scope="list-row"
                data-part="root"
                className="device-ledger-row"
                data-selected={isSelected ? "" : undefined}
                data-focus-origin="device-trigger"
                data-focus-target={`device:${device.deviceId}:${device.deviceGeneration}`}
                onClick={() =>
                  onSelect({ deviceId: device.deviceId, deviceGeneration: device.deviceGeneration })
                }
                aria-label={messages.devices.openDetails(name, device.deviceGeneration)}
              >
                <span data-scope="list-row" data-part="icon" aria-hidden="true">
                  <Laptop size={18} />
                </span>
                <span data-scope="list-row" data-part="label" className="device-ledger-identity">
                  <span className="device-ledger-name-line">
                    <strong>{name}</strong>
                    <DeviceStateCue status={device.status} />
                  </span>
                  <small className="device-ledger-meta-line">
                    {messages.common.generation(device.deviceGeneration)} &middot;{" "}
                    {device.irohEndpointId === null
                      ? messages.devices.endpointUnavailable
                      : messages.devices.endpointAvailable}
                  </small>
                </span>
                <span data-scope="list-row" data-part="end" aria-hidden="true">
                  <ChevronRight size={17} />
                </span>
              </button>
            </li>
          );
        })}
      </ol>
    </section>
  );
}
