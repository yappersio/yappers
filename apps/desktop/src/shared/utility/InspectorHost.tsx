import { ActivitySidebar } from "../../features/activity/ActivitySidebar";
import { useNavigate } from "react-router";
import { DeviceInspector } from "../../features/devices/DeviceInspector";
import { ConversationProfileDrawer } from "../../features/messages/ConversationProfileDrawer";
import { MessagesAppearanceInspector } from "../../features/messages/appearance/MessagesAppearanceInspector";
import { SpaceAccessInspector } from "../../features/spaces/SpaceAccessInspector";
import { SpaceJoinRequestsInspector } from "../../features/spaces/SpaceJoinRequestsInspector";
import { projectReadyDevices } from "../../features/devices/deviceModel";
import {
  canonicalStore,
  useCanonicalStore,
} from "../../state/canonical/canonicalStore";
import { useUtilityStore } from "../../state/utility/utilityStore";
import {
  productLocationState,
  productRoutePaths,
} from "../../app/router/routeDescriptors";
import { useUiLayoutStore } from "../../state/layout/uiLayoutStore";

export function InspectorHost() {
  const navigate = useNavigate();
  const inspector = useUtilityStore((state) => state.inspector);
  const closeInspector = useUtilityStore((state) => state.closeInspector);
  const openFloating = useUtilityStore((state) => state.openFloating);
  const loadState = useCanonicalStore((state) => state.loadState);
  const layoutDocument = useUiLayoutStore((state) => state.document);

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
      : descriptor.kind === "device-detail"
        ? `${descriptor.target.deviceId}:${descriptor.target.deviceGeneration}`
        : descriptor.kind === "conversation-profile"
          ? descriptor.target.peerAccountId
          : descriptor.kind === "space-settings" ||
              descriptor.kind === "space-join-requests"
            ? descriptor.target.spaceId
            : descriptor.target.scope;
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
              state: productLocationState(accountId),
            });
          }}
          onHelp={() => void openHelp()}
        />
      ) : descriptor.kind === "device-detail" ? (
        <DeviceInspector
          projection={projectReadyDevices(loadState.snapshot.account)!}
          target={descriptor.target}
          sessionId={sessionId}
          onClose={() => void closeInspector(sessionId)}
        />
      ) : descriptor.kind === "messages-appearance" &&
        layoutDocument?.accountId === accountId ? (
        <MessagesAppearanceInspector
          document={layoutDocument}
          sessionId={sessionId}
          target={descriptor.target}
          onClose={() => void closeInspector(sessionId)}
        />
      ) : descriptor.kind === "conversation-profile" ? (
        <ConversationProfileDrawer
          accountId={accountId}
          contact={
            loadState.snapshot.account.contacts.find(
              (contact) =>
                contact.accountId === descriptor.target.peerAccountId,
            ) ?? null
          }
          target={descriptor.target}
          sessionId={sessionId}
          onSnapshot={(snapshot) =>
            canonicalStore.getState().acceptSnapshot(snapshot)
          }
          onClose={() => void closeInspector(sessionId)}
        />
      ) : descriptor.kind === "space-settings" ? (
        <SpaceAccessInspector
          descriptor={descriptor}
          currentAccountId={accountId}
          canonicalRevision={loadState.snapshot.revision}
          sessionId={sessionId}
          onClose={() => void closeInspector(sessionId)}
        />
      ) : descriptor.kind === "space-join-requests" ? (
        <SpaceJoinRequestsInspector
          descriptor={descriptor}
          currentAccountId={accountId}
          canonicalRevision={loadState.snapshot.revision}
          sessionId={sessionId}
          onClose={() => void closeInspector(sessionId)}
        />
      ) : null}
    </div>
  );
}
