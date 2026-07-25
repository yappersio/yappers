import {
  Fingerprint,
  KeyRound,
  Laptop,
  Link2,
  ShieldCheck,
} from "lucide-react";

import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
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
        <div>
          <span className="devices-eyebrow">
            <ShieldCheck aria-hidden="true" size={15} />
            {messages.devices.authorityEyebrow}
          </span>
          <h1 id="devices-heading">{messages.devices.title}</h1>
          <p>{messages.devices.routeDescription}</p>
        </div>
        <dl className="devices-authority-summary">
          <div>
            <dt>
              <Fingerprint aria-hidden="true" size={15} />
              {messages.devices.account}
            </dt>
            <dd>
              <code>{shortId(projection.accountId)}</code>
            </dd>
          </div>
          {local !== undefined && (
            <div>
              <dt>
                <Laptop aria-hidden="true" size={15} />
                {messages.devices.localGeneration}
              </dt>
              <dd>{local.deviceGeneration}</dd>
            </div>
          )}
          <div>
            <dt>
              <KeyRound aria-hidden="true" size={15} />
              {messages.devices.adminState}
            </dt>
            <dd>
              {projection.isAdmin
                ? messages.devices.adminAvailable
                : messages.devices.adminUnavailable}
            </dd>
          </div>
          <div className="devices-governance-actions">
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
          </div>
        </dl>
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

      <section className="devices-security-notes">
        <h2>{messages.devices.securityNotesTitle}</h2>
        <ul>
          <li>{messages.devices.rootSeedNote}</li>
          <li>{messages.devices.pairingNote}</li>
          <li>{messages.devices.revocationNote}</li>
        </ul>
      </section>
    </main>
  );
}
