import { ActivitySidebar } from "../../features/activity/ActivitySidebar";
import { useNavigate } from "react-router";
import { ContentSettingsSidebar } from "../../features/content-settings/ContentSettingsSidebar";
import { DeviceInspector } from "../../features/devices/DeviceInspector";
import { projectReadyDevices } from "../../features/devices/deviceModel";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { useUtilityStore } from "../../state/utility/utilityStore";
import {
  productLocationState,
  productRoutePaths,
} from "../../app/router/routeDescriptors";

export function InspectorHost() {
  const navigate = useNavigate();
  const inspector = useUtilityStore((state) => state.inspector);
  const closeInspector = useUtilityStore((state) => state.closeInspector);
  const openFloating = useUtilityStore((state) => state.openFloating);
  const loadState = useCanonicalStore((state) => state.loadState);

  if (
    inspector.status === "closed" ||
    loadState.kind !== "ready" ||
    loadState.snapshot.account.state !== "ready"
  ) {
    return null;
  }

  const { descriptor, sessionId } = inspector;
  const accountId = loadState.snapshot.account.accountId;
  const target =
    descriptor.kind === "network-activity"
      ? descriptor.target.scope
      : descriptor.kind === "content-settings"
        ? descriptor.target.section
        : `${descriptor.target.deviceId}:${descriptor.target.deviceGeneration}`;
  const openHelp = () =>
    openFloating({
      kind: "inspector-help",
      target: { inspectorKind: descriptor.kind },
      ownerSessionId: sessionId,
      origin: "inspector-help-trigger",
    });

  return (
    <div
      className="utility-inspector-host"
      data-utility-kind={descriptor.kind}
      data-utility-target={target}
      data-utility-session={sessionId}
    >
      {descriptor.kind === "network-activity" ? (
        <ActivitySidebar
          revision={loadState.snapshot.revision}
          contacts={loadState.snapshot.account.contacts}
          onClose={() => void closeInspector(sessionId)}
          onViewAll={() => {
            closeInspector(sessionId);
            void navigate(productRoutePaths.activity, {
              state: productLocationState(
                accountId,
              ),
            });
          }}
          onHelp={() => void openHelp()}
        />
      ) : descriptor.kind === "content-settings" ? (
        <ContentSettingsSidebar
          onClose={() => void closeInspector(sessionId)}
          onHelp={() => void openHelp()}
        />
      ) : (
        <DeviceInspector
          projection={projectReadyDevices(loadState.snapshot.account)!}
          target={descriptor.target}
          sessionId={sessionId}
          onClose={() => void closeInspector(sessionId)}
        />
      )}
    </div>
  );
}
