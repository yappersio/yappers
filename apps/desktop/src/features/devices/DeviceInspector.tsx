import {
  Check,
  Copy,
  Laptop,
  ShieldAlert,
} from "lucide-react";
import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { useEffect, useRef, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import {
  HubButton,
  HubIconButton,
} from "../../shared/ui/primitive/HubButton";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { createTargetRequestCoordinator } from "../feedback/targetRequestCoordinator";
import type {
  DevicesProjection,
  DeviceTarget,
} from "./deviceModel";
import { deviceTargetKey, findProjectedDevice } from "./deviceModel";
import { DeviceStateCue } from "./DeviceStateCue";
import { canRevokeDevice } from "./governanceModel";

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
  const requests = useRef(createTargetRequestCoordinator());
  const [copied, setCopied] = useState<
    "device" | "endpoint" | "manifest" | null
  >(null);
  const device = findProjectedDevice(projection, target);
  const targetKey = deviceTargetKey(target);

  useEffect(() => {
    requests.current.activate({
      targetId: target.deviceId,
      generation: target.deviceGeneration,
    });
    setCopied(null);
    return () => requests.current.activate(null);
  }, [target.deviceGeneration, target.deviceId]);

  async function copyValue(
    kind: "device" | "endpoint" | "manifest",
    value: string,
  ) {
    const requestTarget = {
      targetId: target.deviceId,
      generation: target.deviceGeneration,
    };
    await requests.current.run(
      requestTarget,
      () => navigator.clipboard.writeText(value),
      () => setCopied(kind),
    );
  }

  return (
    <aside
      className="device-inspector"
      aria-labelledby="device-inspector-title"
      data-device-target={targetKey}
      data-request-generation={sessionId}
    >
      <header className="device-inspector-header">
        <div>
          <span>{messages.devices.inspectorEyebrow}</span>
          <h2 id="device-inspector-title">
            {device?.isLocal
              ? messages.devices.localDevice
              : messages.devices.deviceName(shortId(target.deviceId))}
          </h2>
        </div>
        <HubIconButton
          type="button"
          size="compact"
          label={messages.devices.closeDetails}
          onClick={onClose}
          autoFocus
        >
          <CloseIcon aria-hidden="true" size={18} />
        </HubIconButton>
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
                {device.isLocal
                  ? messages.devices.localMarker
                  : messages.devices.remoteMarker}
              </strong>
              <DeviceStateCue status={device.status} />
            </div>
          </div>

          <dl className="device-detail-list">
            <DetailRow
              label={messages.devices.deviceId}
              value={device.deviceId}
              copied={copied === "device"}
              copyLabel={messages.devices.copyDeviceId}
              onCopy={() => void copyValue("device", device.deviceId)}
            />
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
                  <span className="device-detail-copy">
                    <code>{device.irohEndpointId}</code>
                    <HubIconButton
                      type="button"
                      size="compact"
                      label={messages.devices.copyEndpointId}
                      onClick={() =>
                        void copyValue("endpoint", device.irohEndpointId!)
                      }
                    >
                      {copied === "endpoint" ? (
                        <Check aria-hidden="true" size={15} />
                      ) : (
                        <Copy aria-hidden="true" size={15} />
                      )}
                    </HubIconButton>
                  </span>
                )}
              </dd>
            </div>
          </dl>

          <details className="device-technical-details">
            <summary>{messages.devices.technicalDetails}</summary>
            <dl>
              <DetailRow
                label={messages.devices.manifestId}
                value={projection.manifestId}
                copied={copied === "manifest"}
                copyLabel={messages.devices.copyManifestId}
                onCopy={() =>
                  void copyValue("manifest", projection.manifestId)
                }
              />
            </dl>
          </details>

          <section className="device-governance-note">
            <h3>{messages.devices.governanceTitle}</h3>
            <p>
              {device.isLocal
                ? messages.devices.localRevokeUnavailable
                : messages.devices.remoteGovernanceDescription}
            </p>
            {canRevokeDevice(device, projection.isAdmin) && (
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
    </aside>
  );
}

function DetailRow({
  label,
  value,
  copied,
  copyLabel,
  onCopy,
}: {
  label: string;
  value: string;
  copied: boolean;
  copyLabel: string;
  onCopy(): void;
}) {
  return (
    <div>
      <dt>{label}</dt>
      <dd className="device-detail-copy">
        <code>{value}</code>
        <HubIconButton
          type="button"
          size="compact"
          label={copyLabel}
          onClick={onCopy}
        >
          {copied ? (
            <Check aria-hidden="true" size={15} />
          ) : (
            <Copy aria-hidden="true" size={15} />
          )}
        </HubIconButton>
      </dd>
    </div>
  );
}
