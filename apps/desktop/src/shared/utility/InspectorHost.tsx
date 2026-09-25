import { ActivitySidebar } from "../../features/activity/ActivitySidebar";
import { useRef } from "react";
import { useNavigate } from "react-router";
import { DeviceInspector } from "../../features/devices/DeviceInspector";
import { ConversationProfileDrawer } from "../../features/messages/ConversationProfileDrawer";
import { MessagesAppearanceInspector } from "../../features/messages/appearance/MessagesAppearanceInspector";
import { projectReadyDevices } from "../../features/devices/deviceModel";
import {
  canonicalStore,
  useCanonicalStore,
} from "../../state/canonical/canonicalStore";
import {
  useUtilityStore,
  utilityStore,
  type InspectorDescriptor,
} from "../../state/utility/utilityStore";
import {
  productLocationState,
  productRoutePaths,
} from "../../app/router/routeDescriptors";
import { useUiLayoutStore } from "../../state/layout/uiLayoutStore";
import { HubSheet, SheetHostContext, type SheetPresentation } from "../ui/overlay/HubSheet";

/** Each inspector's own title, which names the sheet around it. */
const INSPECTOR_TITLE_IDS = {
  "network-activity": "activity-sidebar-title",
  "device-detail": "device-inspector-title",
  "conversation-profile": "conversation-profile-title",
  "messages-appearance": "messages-appearance-title",
} as const;

/**
 * The Utility Layer's inspector (design-system 7.7): one at a time, in one
 * `HubSheet`, docked in the shell's context column when it passes
 * `presentation="docked"`, else an overlay sheet. Frames inside read the
 * presentation from `SheetHostContext`. Escape closes the inspector through
 * the layer stack, except while the command surface is open (the key is its).
 */
export function InspectorHost({ presentation = "overlay" }: { presentation?: SheetPresentation }) {
  const navigate = useNavigate();
  const inspector = useUtilityStore((state) => state.inspector);
  const closeInspector = useUtilityStore((state) => state.closeInspector);
  const openFloating = useUtilityStore((state) => state.openFloating);
  const loadState = useCanonicalStore((state) => state.loadState);
  const layoutDocument = useUiLayoutStore((state) => state.document);
  // The last open inspector, drawn while the sheet plays its exit.
  const last = useRef<{ descriptor: InspectorDescriptor; sessionId: number } | null>(null);
  if (inspector.status === "open") {
    last.current = { descriptor: inspector.descriptor, sessionId: inspector.sessionId };
  }
  const shown = last.current;

  if (shown === null || loadState.kind !== "ready" || loadState.snapshot.account.state !== "ready") {
    return null;
  }

  const open = inspector.status === "open";
  const { descriptor, sessionId } = shown;
  const accountId = loadState.snapshot.account.accountId;
  const target =
    descriptor.kind === "network-activity"
      ? descriptor.target.scope
      : descriptor.kind === "device-detail"
        ? `${descriptor.target.deviceId}:${descriptor.target.deviceGeneration}`
        : descriptor.kind === "conversation-profile"
          ? descriptor.target.peerAccountId
          : descriptor.target.scope;
  const openHelp = () =>
    openFloating({
      kind: "inspector-help",
      target: { inspectorKind: descriptor.kind },
      ownerSessionId: sessionId,
      origin: "inspector-help-trigger",
    });

  return (
    <HubSheet
      presentation={presentation}
      open={open}
      onClose={() => void closeInspector(sessionId)}
      // The control that opened it toggles it: its own press is not an outside press.
      inside={(target) =>
        target instanceof Element && target.closest(`[data-focus-origin="${descriptor.origin}"]`) !== null
      }
      onEscape={() => {
        if (utilityStore.getState().command.status === "open") return false;
        closeInspector(sessionId);
        return true;
      }}
      header={null}
      labelledBy={INSPECTOR_TITLE_IDS[descriptor.kind]}
      className="utility-inspector-host"
      contentProps={{
        "data-utility-kind": descriptor.kind,
        "data-utility-target": target,
        "data-utility-session": String(sessionId),
      }}
    >
      <SheetHostContext.Provider value={{ presentation }}>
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
        ) : null}
      </SheetHostContext.Provider>
    </HubSheet>
  );
}
