import { Laptop, ShieldAlert } from "lucide-react";
import { useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubCopyField } from "../../shared/ui/primitive/HubCopyField";
import { HubDisclosure } from "../../shared/ui/primitive/HubDisclosure";
import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { DeviceStateCue } from "./DeviceStateCue";
import { deviceTargetKey, findProjectedDevice, type DevicesProjection, type DeviceTarget } from "./deviceModel";
import { canRevokeDevice } from "./governanceModel";

/**
 * The device inspector (design-system 10.15, C): identity, device id,
 * generation and endpoint as copy fields, a technical-details disclosure and
 * the governance note with Revoke. Content for `ContextSlot`. The prop shape
 * (`projection`, `target`, `sessionId`) matches `shared/utility/InspectorHost.tsx`
 * (shared, unedited): a device selected from Home or the command palette
 * still opens this same component as its Utility Layer overlay; `device` is
 * `null` once the target drops out of the account snapshot -- the stale,
 * "removed" state.
 */
export function DeviceInspector({
  projection,
  target,
  sessionId,
  onClose,
}: {
  projection: DevicesProjection;
  target: DeviceTarget;
  sessionId: number;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const openModal = useUtilityStore((state) => state.openModal);
  const [detailsOpen, setDetailsOpen] = useState(false);
  const device = findProjectedDevice(projection, target);
  const manifestId = projection.manifestId;
  const isAdmin = projection.isAdmin;

  return (
    <div className="device-inspector" data-device-target={deviceTargetKey(target)} data-request-generation={sessionId}>
      <header className="device-inspector-header">
        <span>{messages.devices.inspectorEyebrow}</span>
        <HubIconButton
          size="compact"
          label={messages.devices.closeDetails}
          onClick={onClose}
          icon={<CloseIcon aria-hidden="true" size={18} />}
        />
      </header>

      {device === null ? (
        <div className="device-inspector-stale" role="status">
          <ShieldAlert aria-hidden="true" size={21} />
          <strong>{messages.devices.removedTitle}</strong>
          <p>{messages.devices.removedDescription}</p>
        </div>
      ) : (
        <div className="device-inspector-body">
          <div className="device-inspector-identity" data-device-state={device.status}>
            <Laptop aria-hidden="true" size={25} />
            <div>
              <strong>
                {device.isLocal ? messages.devices.localMarker : messages.devices.remoteMarker}
              </strong>
              <DeviceStateCue status={device.status} />
            </div>
          </div>

          <dl className="device-detail-list">
            <div>
              <dt>{messages.devices.deviceId}</dt>
              <dd>
                <HubCopyField
                  value={device.deviceId}
                  label={messages.devices.deviceId}
                  copyLabel={messages.devices.copyDeviceId}
                  copiedLabel={messages.devices.deviceIdCopied}
                  failedLabel={messages.devices.deviceIdCopyFailed}
                  format="middle"
                />
              </dd>
            </div>
            <div>
              <dt>{messages.devices.generationLabel}</dt>
              <dd>{device.deviceGeneration}</dd>
            </div>
            <div>
              <dt>{messages.devices.endpoint}</dt>
              <dd>
                {device.irohEndpointId === null ? (
                  messages.devices.endpointNotProjected
                ) : (
                  <HubCopyField
                    value={device.irohEndpointId}
                    label={messages.devices.endpoint}
                    copyLabel={messages.devices.copyEndpointId}
                    copiedLabel={messages.devices.endpointIdCopied}
                    failedLabel={messages.devices.endpointIdCopyFailed}
                    format="middle"
                  />
                )}
              </dd>
            </div>
          </dl>

          <HubDisclosure
            open={detailsOpen}
            onOpenChange={setDetailsOpen}
            trigger={messages.devices.technicalDetails}
          >
            <dl className="device-detail-list">
              <div>
                <dt>{messages.devices.manifestId}</dt>
                <dd>
                  <HubCopyField
                    value={manifestId}
                    label={messages.devices.manifestId}
                    copyLabel={messages.devices.copyManifestId}
                    copiedLabel={messages.devices.manifestCopied}
                    failedLabel={messages.devices.manifestCopyFailed}
                    format="middle"
                  />
                </dd>
              </div>
            </dl>
          </HubDisclosure>

          <section className="device-governance-note">
            <h3>{messages.devices.governanceTitle}</h3>
            <p>
              {device.isLocal
                ? messages.devices.localRevokeUnavailable
                : messages.devices.remoteGovernanceDescription}
            </p>
            {canRevokeDevice(device, isAdmin) && (
              <HubButton
                type="button"
                variant="danger"
                data-focus-origin="device-revoke-trigger"
                onClick={() =>
                  void openModal({
                    kind: "revoke-device",
                    target: {
                      deviceId: device.deviceId,
                      deviceGeneration: device.deviceGeneration,
                    },
                    origin: "device-revoke-trigger",
                  })
                }
              >
                {messages.devices.revokeAccess}
              </HubButton>
            )}
          </section>
        </div>
      )}
    </div>
  );
}
