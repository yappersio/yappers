import { DeviceConnectionCue } from "./DeviceConnectionCue";
import { KeyRound, Laptop, ShieldAlert, ShieldOff } from "lucide-react";
import { useState } from "react";

import { removeDevices } from "../../bridge/backend";
import { useRootPassword } from "../lock/useRootPassword";
import { commandErrorCode } from "../../bridge/commandErrors";
import { formatDateTime } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { SheetPanel } from "../../shared/ui/overlay/HubSheet";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubCopyField } from "../../shared/ui/primitive/HubCopyField";
import { HubDisclosure } from "../../shared/ui/primitive/HubDisclosure";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { DeviceRemovalCue } from "./DeviceRemovalCue";
import { RenameDeviceDialog } from "./RenameDeviceDialog";
import { deviceConnectionLastSeenMs } from "./deviceConnectionModel";
import { useDeviceConnectionView } from "./deviceConnectionStore";
import { DeviceStateCue } from "./DeviceStateCue";
import { DeviceCleanupPicker } from "./DeviceCleanupPicker";
import { deviceRevokeRequest, type DeviceCleanupChoice } from "./deviceRevoke";
import {
  deviceDisplayName,
  deviceTargetKey,
  findProjectedDevice,
  type DevicesProjection,
  type DeviceTarget,
} from "./deviceModel";
import { revokeNote, type RevokeNote } from "./governanceModel";

/**
 * The device inspector (design-system 10.15, C), in plain words: who the device is (named by its
 * id's start, marked "This device" for the one in use), its status, the ids and the key version
 * folded into "Technical details", and one sentence on revoking with the Revoke button, which
 * asks through the confirmation service. Content for `ContextSlot`, on the sheet's panel inset.
 * Between the status and the technical details go the rows of what this machine knows of the
 * device (a name, a platform, when it was added and when it was last active); a row shows only
 * what is known, and a device this machine knows nothing of shows none.
 * The prop shape (`projection`, `target`, `sessionId`) matches `shared/utility/InspectorHost.tsx`
 * (shared, unedited): a device selected from Home or the command palette still opens this same
 * component as its Utility Layer overlay; `device` is `null` once the target drops out of the
 * account snapshot -- the stale, "not found" state. `embedded` is for the phone's one side
 * panel, whose own header already names the panel and holds its close: the inspector then
 * draws no second header or close.
 */
export function DeviceInspector({
  projection,
  target,
  sessionId,
  onClose,
  embedded = false,
}: {
  projection: DevicesProjection;
  target: DeviceTarget;
  sessionId: number;
  onClose(): void;
  embedded?: boolean;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.devices;
  const confirm = useConfirm();
  const password = useRootPassword(projection.accountId);
  const openModal = useUtilityStore((state) => state.openModal);
  const [detailsOpen, setDetailsOpen] = useState(false);
  const [retryingRemoval, setRetryingRemoval] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const device = findProjectedDevice(projection, target);
  const connection = useDeviceConnectionView(projection.accountId, device);
  const lastSeenMs = device === null ? null : deviceConnectionLastSeenMs(device, connection);
  const name =
    device === null ? text.inspectorTitle : deviceDisplayName(device, projection.devices, text);

  async function retryRemoval() {
    if (device === null || device.removal !== "failed") return;
    setRetryingRemoval(true);
    try {
      const secret = await password.request();
      if (secret === null) return;
      const result = await removeDevices(
        [{ deviceId: device.deviceId, deviceGeneration: device.deviceGeneration }],
        secret === "" ? undefined : secret,
      );
      if (result.snapshot !== null) canonicalStore.getState().acceptSnapshot(result.snapshot);
      if (result.removed > 0) toast.show({ tone: "positive", title: text.restore.removed(result.removed) });
      if (result.incomplete) toast.show({ tone: "warning", title: text.restore.removeIncomplete });
    } catch (error) {
      toast.show({
        tone: "danger",
        title: text.error(commandErrorCode(error)),
        dedupeKey: "device-removal-retry",
      });
    } finally {
      setRetryingRemoval(false);
    }
  }

  async function revoke() {
    const secret = await password.request();
    if (secret === null) return;
    const pending = device?.status === "pending";
    // Only an active device can have sent messages worth cleaning up.
    const cleanup: DeviceCleanupChoice | undefined =
      device?.status === "active" ? { windowMs: null, deleted: null, error: null } : undefined;
    const request = deviceRevokeRequest({
      accountId: projection.accountId,
      target,
      name,
      text,
      pending,
      cleanup,
      onSnapshot: (snapshot) => canonicalStore.getState().acceptSnapshot(snapshot),
      rootPassword: secret === "" ? undefined : secret,
    });
    const answer = await confirm(
      cleanup === undefined
        ? request
        : { ...request, details: <DeviceCleanupPicker target={target} choice={cleanup} text={text} /> },
    );
    if (answer.status === "confirmed") {
      toast.show({ tone: "positive", title: pending ? text.removeDone : text.revoked });
      if (cleanup?.deleted != null) {
        toast.show({ tone: "positive", title: text.cleanupDone(cleanup.deleted) });
      } else if (cleanup?.error != null) {
        toast.show({
          tone: "danger",
          title: text.error(cleanup.error),
          dedupeKey: "device-cleanup-failed",
        });
      }
    }
  }

  return (
    <>
    <SheetPanel data-device-target={deviceTargetKey(target)} data-request-generation={sessionId}>
      {!embedded && (
      <header className="device-inspector-header">
        <span className="device-inspector-icon" aria-hidden="true">
          {device === null ? <ShieldAlert size={20} /> : <Laptop size={20} />}
        </span>
        <div className="device-inspector-heading">
          <h2 id="device-inspector-title" className="device-inspector-title" data-type="panel-title">
            {name}
          </h2>
          {device?.isLocal === true && (
            <span className="device-inspector-marker" data-type="caption">
              {text.localDevice}
            </span>
          )}
        </div>
        <HubIconButton
          className="device-inspector-close"
          size="sm"
          label={text.closeDetails}
          onClick={onClose}
          icon={<CloseIcon aria-hidden="true" size={18} />}
        />
      </header>
      )}

      {device === null ? (
        <div className="device-inspector-stale" role="status">
          <strong>{text.removedTitle}</strong>
          <p>{text.removedDescription}</p>
        </div>
      ) : (
        <>
          <dl className="device-facts">
            <div>
              <dt data-type="section-label">{text.statusLabel}</dt>
              <dd className="device-status-facts">
                <DeviceStateCue status={device.status} />
                {device.removal != null
                  ? <DeviceRemovalCue removal={device.removal} />
                  : <DeviceConnectionCue accountId={projection.accountId} device={device} connection={connection} />}
                {device.removal === "failed" && projection.isAdmin && (
                  <HubButton
                    type="button"
                    size="sm"
                    variant="secondary"
                    state={Boolean(retryingRemoval) ? "busy" : "idle"}
                    disabled={retryingRemoval}
                    onClick={() => void retryRemoval()}
                  >
                    {text.retryRemoval(1)}
                  </HubButton>
                )}
              </dd>
            </div>
            {(device.name !== null || device.isLocal || embedded) && (
              <div>
                <dt data-type="section-label">{text.nameLabel}</dt>
                <dd dir="auto">
                  {device.name ?? name}
                  {device.isLocal && (
                    <HubButton
                      type="button"
                      size="sm"
                      variant="secondary"
                      onClick={() => setRenaming(true)}
                    >
                      {text.rename}
                    </HubButton>
                  )}
                </dd>
              </div>
            )}
            {device.platform !== null && (
              <div>
                <dt data-type="section-label">{text.platformLabel}</dt>
                <dd>{text.platform(device.platform)}</dd>
              </div>
            )}
            {device.addedAtMs !== null && (
              <div>
                <dt data-type="section-label">{text.addedLabel}</dt>
                <dd>{formatDateTime(device.addedAtMs, localeTag)}</dd>
              </div>
            )}
            {!device.isLocal && lastSeenMs !== null && (
              <div>
                <dt data-type="section-label">{text.lastSeenLabel}</dt>
                <dd>{formatDateTime(lastSeenMs, localeTag)}</dd>
              </div>
            )}

          </dl>

          <HubDisclosure
            open={detailsOpen}
            onOpenChange={setDetailsOpen}
            trigger={text.technicalDetails}
          >
            <dl className="device-facts">
              <div>
                <dt data-type="section-label">{text.deviceId}</dt>
                <dd>
                  <HubCopyField
                    value={device.deviceId}
                    label={text.deviceId}
                    copyLabel={text.copyDeviceId}
                    copiedLabel={text.deviceIdCopied}
                    failedLabel={text.deviceIdCopyFailed}
                  />
                </dd>
              </div>
              <div>
                <dt data-type="section-label">{text.endpoint}</dt>
                <dd>
                  {device.irohEndpointId === null ? (
                    text.endpointNotProjected
                  ) : (
                    <HubCopyField
                      value={device.irohEndpointId}
                      label={text.endpoint}
                      copyLabel={text.copyEndpointId}
                      copiedLabel={text.endpointIdCopied}
                      failedLabel={text.endpointIdCopyFailed}
                    />
                  )}
                </dd>
              </div>
              <div>
                <dt data-type="section-label">{text.keyVersion}</dt>
                <dd data-numeric="">{device.deviceGeneration}</dd>
              </div>
              <div>
                <dt data-type="section-label">{text.manifestId}</dt>
                <dd>
                  <HubCopyField
                    value={projection.manifestId}
                    label={text.manifestId}
                    copyLabel={text.copyManifestId}
                    copiedLabel={text.manifestCopied}
                    failedLabel={text.manifestCopyFailed}
                  />
                </dd>
              </div>
            </dl>
          </HubDisclosure>

          {device.removal == null && (
            <RevokeSection
              note={revokeNote(device, projection.isAdmin)}
              text={text}
              onRevoke={() => void revoke()}
              onEnableAdmin={() =>
                void openModal({
                  kind: "enable-device-admin",
                  target: { accountId: projection.accountId },
                  origin: "device-admin-trigger",
                })
              }
            />
          )}
        </>
      )}
    </SheetPanel>
    {renaming && device?.isLocal === true && (
      <RenameDeviceDialog
        currentName={device.name ?? ""}
        onSnapshot={(snapshot) => canonicalStore.getState().acceptSnapshot(snapshot)}
        onClose={() => setRenaming(false)}
      />
    )}
    {password.prompt}
    </>
  );
}

/** One sentence on revoking, and the button only where the device can be revoked. */
function RevokeSection({
  note,
  text,
  onRevoke,
  onEnableAdmin,
}: {
  note: RevokeNote;
  text: MessageCatalog["devices"];
  onRevoke(): void;
  onEnableAdmin(): void;
}) {
  return (
    <section className="device-inspector-revoke">
      <p data-type="body">{revokeSentence(note, text)}</p>
      {(note === "revoke" || note === "remove") && (
        <HubButton
          type="button"
          variant="danger"
          icon={<ShieldOff aria-hidden="true" size={16} />}
          onClick={onRevoke}
        >
          {note === "remove" ? text.removeDevice : text.revokeDevice}
        </HubButton>
      )}
      {note === "needs-admin" && (
        <HubButton
          type="button"
          variant="secondary"
          icon={<KeyRound aria-hidden="true" size={16} />}
          data-focus-origin="device-admin-trigger"
          onClick={onEnableAdmin}
        >
          {text.enableAdmin}
        </HubButton>
      )}
    </section>
  );
}

function revokeSentence(note: RevokeNote, text: MessageCatalog["devices"]): string {
  switch (note) {
    case "revoke":
      return text.revokeExplanation;
    case "remove":
      return text.neverConnectedNote;
    case "local":
      return text.revokeLocalNote;
    case "revoked":
      return text.revokedNote;
    case "needs-admin":
      return text.revokeNeedsAdminNote;
    case "unavailable":
      return text.revokeUnavailableNote;
  }
}
