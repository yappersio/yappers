import { ActivitySidebar } from "../../features/activity/ActivitySidebar";
import { ContentSettingsSidebar } from "../../features/content-settings/ContentSettingsSidebar";
import { DeviceInspector } from "../../features/devices/DeviceInspector";
import { projectReadyDevices } from "../../features/devices/deviceModel";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { useUtilityStore } from "../../state/utility/utilityStore";

export function InspectorHost() {
  const inspector = useUtilityStore((state) => state.inspector);
  const closeInspector = useUtilityStore((state) => state.closeInspector);
  const openModal = useUtilityStore((state) => state.openModal);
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
          onViewAll={() =>
            void openModal({
              kind: "activity-history",
              target: { scope: "all" },
              origin: descriptor.origin,
            })
          }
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
