import { ArrowLeft, KeyRound, Link2 } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useLocation, useNavigate } from "react-router";

import { useSnapshotCoordinator } from "../../app/bootstrap/SnapshotOwner";
import { openedFromSettings } from "../../app/router/routeDescriptors";
import { ContextSlot, StageHeaderSlot, useContextColumn } from "../../app/shell/RegionSlots";
import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { MobileHeaderTool } from "../../mobile/MobileHeaderTool";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubDisclosure } from "../../shared/ui/primitive/HubDisclosure";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { DeviceInspector } from "./DeviceInspector";
import { DeviceRemovalNotice } from "./DeviceRemovalNotice";
import { ConnectedPeers } from "./ConnectedPeers";
import { CurrentDeviceRevocationNotice } from "./CurrentDeviceRevocation";
import { useDeviceRevocation } from "./deviceRevocationState";
import { deviceRevocationProjection } from "./deviceRevocationProjection";
import { DeviceLedger } from "./DeviceLedger";
import { DevicesNav } from "./DevicesNav";
import { deviceStateCounts, deviceTargetKey, selectedDeviceAfterPanel, type DevicesProjection, type DeviceTarget } from "./deviceModel";
import { HubTermTip } from "../../shared/ui/primitive/HubInfoTip";

/** The page's title, after the way back to Settings when Settings' navigator opened it (F20). */
function DevicesTitle() {
  const { messages } = useI18n();
  const location = useLocation();
  const navigate = useNavigate();
  // A phone's app bar already has its Back.
  const back = !isMobileRuntime() && openedFromSettings(location.state);
  return (
    <div data-scope="devices-header" data-part="lead"
      className="hub-has-scope hub-scope-devices-header hub-has-part hub-part-lead"
    >
      {back && (
        <HubIconButton
          label={messages.devices.backToSettings}
          icon={<ArrowLeft aria-hidden="true" size={18} />}
          onClick={() => void navigate(-1)}
        />
      )}
      <h1
        data-stage-heading=""
        id="devices-heading"
        data-scope="devices-header"
        data-part="title"
        data-type="channel-title"
        className="hub-has-scope hub-scope-devices-header hub-has-part hub-part-title"
      >
        {messages.devices.title}
      </h1>
    </div>
  );
}

/**
 * Devices (design-system 10.15): the ledger (N, `DevicesNav`), the header
 * action and device map plus security notes (S), the selected device's
 * inspector (C). `projection` is `null` when the account snapshot did not
 * project the device set (finding F-05): a Refresh re-runs the existing
 * snapshot fetch rather than a blank screen.
 */
export function DevicesRoute({
  projection: canonicalProjection,
}: {
  projection: DevicesProjection | null;
}) {
  const { messages } = useI18n();
  const { projection, revoked } = deviceRevocationProjection(canonicalProjection, useDeviceRevocation());
  const openModal = useUtilityStore((state) => state.openModal);
  const coordinator = useSnapshotCoordinator();
  const context = useContextColumn();
  const [selected, setSelected] = useState<{ target: DeviceTarget; sessionId: number } | null>(null);
  const [detailsOpen, setDetailsOpen] = useState(false);
  const nextSessionId = useRef(1);
  const mobile = isMobileRuntime();

  useEffect(() => {
    if (selected === null) return;
    const next = selectedDeviceAfterPanel(selected.target, mobile, context.mode === "overlay", context.shown);
    if (next === null) setSelected(null);
  }, [context.mode, context.shown, mobile, selected]);

  if (projection === null) {
    return (
      <>
        <DevicesNav devices={[]} selected={null} onSelect={() => undefined} />
        <StageHeaderSlot>
          <div data-scope="devices-header" data-part="root"
            className="hub-has-scope hub-scope-devices-header hub-has-part hub-part-root"
          >
            <DevicesTitle />
          </div>
        </StageHeaderSlot>
        <main className="devices-route hub-empty-body" aria-labelledby="devices-heading">
          <HubEmptyState
            kind="error"
            size="page"
            title={messages.devices.unavailableTitle}
            description={messages.devices.unavailableDescription}
            actions={
              <HubButton type="button" onClick={() => void coordinator.refresh()}>
                {messages.common.retry}
              </HubButton>
            }
          />
          <CurrentDeviceRevocationNotice />
        </main>
      </>
    );
  }

  const counts = deviceStateCounts(projection.devices);
  const local = projection.devices.find(
    (device) =>
      device.deviceId === projection.localDeviceId &&
      device.deviceGeneration === projection.localDeviceGeneration,
  );
  const onlyThisDevice = local !== undefined && projection.devices.length === 1;

  function inspect(target: DeviceTarget) {
    setSelected({ target, sessionId: nextSessionId.current++ });
    // Selecting a device shows a hidden docked column; it never re-toggles an open one.
    context.reveal();
  }

  const primaryAction = revoked ? null : projection.isAdmin ? (
    <HubButton
      type="button"
      variant="primary"
      icon={<Link2 aria-hidden="true" size={16} />}
      data-focus-origin="device-pair-trigger"
      onClick={() =>
        void openModal({
          kind: "pair-device",
          target: { accountId: projection.accountId },
          origin: "device-pair-trigger",
        })
      }
    >
      {messages.devices.pairDevice}
    </HubButton>
  ) : (
    <HubButton
      type="button"
      variant="primary"
      icon={<KeyRound aria-hidden="true" size={16} />}
      data-focus-origin="device-admin-trigger"
      onClick={() =>
        void openModal({
          kind: "enable-device-admin",
          target: { accountId: projection.accountId },
          origin: "device-admin-trigger",
        })
      }
    >
      {messages.devices.enableAdmin}
    </HubButton>
  );

  const selectedTarget = selected?.target ?? null;
  const ledger = { accountId: projection.accountId, devices: projection.devices, selected: selectedTarget, onSelect: inspect };

  return (
    <>
      {!mobile && <DevicesNav {...ledger} />}
      {mobile && !revoked && !onlyThisDevice && <MobileHeaderTool>
        <HubIconButton label={projection.isAdmin ? messages.devices.pairDevice : messages.devices.enableAdmin}
          icon={projection.isAdmin ? <Link2 size={22} /> : <KeyRound size={22} />}
          data-focus-origin={projection.isAdmin ? "device-pair-trigger" : "device-admin-trigger"}
          onClick={() => void openModal({ kind: projection.isAdmin ? "pair-device" : "enable-device-admin",
            target: { accountId: projection.accountId }, origin: projection.isAdmin ? "device-pair-trigger" : "device-admin-trigger" })} />
      </MobileHeaderTool>}
      <StageHeaderSlot>
        <div data-scope="devices-header" data-part="root"
          className="hub-has-scope hub-scope-devices-header hub-has-part hub-part-root"
        >
          <DevicesTitle />
          {/* With only this device, the empty state below holds the one Pair action (THEME2: never
              the same button twice on one screen). */}
          {!onlyThisDevice && (
            <div data-scope="devices-header" data-part="actions"
              className="hub-has-scope hub-scope-devices-header hub-has-part hub-part-actions"
            >
              {primaryAction}
              {!revoked && projection.isAdmin && <HubTermTip term="devicePairing" />}
            </div>
          )}
        </div>
      </StageHeaderSlot>

      <main className="devices-route hub-empty-body" aria-labelledby="devices-heading">
        <div className="hub-visually-hidden" role="status">
          <span>{messages.devices.activeCount(counts.active)}</span>
          <span>{messages.devices.inactiveCount(counts.inactive)}</span>
          <span>{messages.devices.pendingCount(counts.pending)}</span>
          <span>{messages.devices.conflictCount(counts.conflict)}</span>
          <span>{messages.devices.revokedCount(counts.revoked)}</span>
        </div>

        {mobile && (
          <>
            <DeviceRemovalNotice devices={projection.devices} onSelect={inspect} />
            {!revoked && <DeviceLedger {...ledger} />}
          </>
        )}

        {revoked ? <CurrentDeviceRevocationNotice /> : local === undefined ? (
          <HubEmptyState
            className="devices-empty"
            kind="error"
            title={messages.devices.emptyTitle}
            description={messages.devices.emptyDescription}
            role="status"
          />
        ) : onlyThisDevice ? (
          <HubEmptyState
            className="devices-empty"
            kind="only-this-device"
            size="panel"
            title={messages.devices.onlyThisDeviceTitle}
            description={messages.devices.onlyThisDeviceDescription}
            actions={primaryAction}
          />
        ) : null}

        {!revoked && local !== undefined && <ConnectedPeers binding={{ accountId: projection.accountId,
          localDeviceId: projection.localDeviceId, localDeviceGeneration: projection.localDeviceGeneration }}
          devices={projection.devices} selected={selectedTarget} onSelect={inspect} />}

        <HubDisclosure
          open={detailsOpen}
          onOpenChange={setDetailsOpen}
          trigger={messages.devices.securityNotesTitle}
          className="devices-security-notes"
        >
          <ul>
            <li>{messages.devices.rootSeedNote}</li>
            <li>{messages.devices.pairingNote}</li>
            <li>{messages.devices.revocationNote}</li>
          </ul>
        </HubDisclosure>
      </main>

      {selected !== null && (
        <ContextSlot title={messages.devices.inspectorTitle}>
          <DeviceInspector
            key={deviceTargetKey(selected.target)}
            projection={projection}
            target={selected.target}
            sessionId={selected.sessionId}
            onClose={() => setSelected(null)}
            embedded={mobile}
          />
        </ContextSlot>
      )}
    </>
  );
}
