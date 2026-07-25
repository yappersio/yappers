import { KeyRound, Link2 } from "lucide-react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { useUtilityStore } from "../../state/utility/utilityStore";
import type { DevicesProjection, DeviceTarget } from "./deviceModel";
import { deviceStateCounts } from "./deviceModel";
import { DeviceField } from "./DeviceField";
import { DeviceLedger } from "./DeviceLedger";

export function DevicesRoute({
  projection,
}: {
  projection: DevicesProjection;
}) {
  const { messages } = useI18n();
  const openInspector = useUtilityStore((state) => state.openInspector);
  const openModal = useUtilityStore((state) => state.openModal);
  const counts = deviceStateCounts(projection.devices);
  const local = projection.devices.find(
    (device) =>
      device.deviceId === projection.localDeviceId &&
      device.deviceGeneration === projection.localDeviceGeneration,
  );

  function inspect(target: DeviceTarget) {
    void openInspector({
      kind: "device-detail",
      target,
      origin: "device-trigger",
    });
  }

  return (
    <main className="devices-route" aria-labelledby="devices-heading">
      <header className="devices-authority-header">
        <h1 className="hub-visually-hidden" id="devices-heading">
          {messages.devices.title}
        </h1>
        {projection.isAdmin ? (
          <HubButton
            type="button"
            variant="primary"
            data-focus-origin="device-pair-trigger"
            onClick={() =>
              void openModal({
                kind: "pair-device",
                target: { accountId: projection.accountId },
                origin: "device-pair-trigger",
              })
            }
          >
            <Link2 aria-hidden="true" size={16} />
            {messages.devices.pairDevice}
          </HubButton>
        ) : (
          <HubButton
            type="button"
            variant="primary"
            data-focus-origin="device-admin-trigger"
            onClick={() =>
              void openModal({
                kind: "enable-device-admin",
                target: { accountId: projection.accountId },
                origin: "device-admin-trigger",
              })
            }
          >
            <KeyRound aria-hidden="true" size={16} />
            {messages.devices.enableAdmin}
          </HubButton>
        )}
      </header>

      <div className="hub-visually-hidden" role="status">
        <span>{messages.devices.activeCount(counts.active)}</span>
        <span>{messages.devices.inactiveCount(counts.inactive)}</span>
        <span>{messages.devices.conflictCount(counts.conflict)}</span>
        <span>{messages.devices.revokedCount(counts.revoked)}</span>
      </div>

      {local === undefined || projection.devices.length === 0 ? (
        <HubEmptyState
          className="devices-empty"
          title={messages.devices.emptyTitle}
          description={messages.devices.emptyDescription}
          role="status"
        />
      ) : (
        <div className="devices-route-grid">
          <DeviceField devices={projection.devices} onSelect={inspect} />
          <DeviceLedger devices={projection.devices} onSelect={inspect} />
        </div>
      )}

      <details className="devices-security-notes">
        <summary>{messages.devices.securityNotesTitle}</summary>
        <ul>
          <li>{messages.devices.rootSeedNote}</li>
          <li>{messages.devices.pairingNote}</li>
          <li>{messages.devices.revocationNote}</li>
        </ul>
      </details>
    </main>
  );
}
