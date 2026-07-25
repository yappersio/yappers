import type { NavigateFunction } from "react-router";

import {
  buildProductRoute,
  buildSettingsRoute,
  productLocationState,
} from "../router/routeDescriptors";
import type {
  InspectorDescriptor,
  ModalDescriptor,
} from "../../state/utility/utilityStore";
import type { CommandIntent } from "./types";
import { executeMessagesContactIntent } from "../targets/messagesContactHandoff";
import { setFriendRequestPrefill } from "../open-intents/friendRequestPrefill";

export function executeCommandIntent(
  intent: CommandIntent,
  accountId: string,
  navigate: NavigateFunction,
  openInspector: (descriptor: InspectorDescriptor) => boolean,
  openModal: (descriptor: ModalDescriptor) => boolean,
): void {
  const state = productLocationState(accountId);
  switch (intent.kind) {
    case "navigate":
      void navigate(
        intent.route.kind === "settings"
          ? buildSettingsRoute(intent.route.section)
          : buildProductRoute(intent.route),
        { state },
      );
      return;
    case "open-person":
      void navigate(buildProductRoute({ kind: "people" }), { state });
      void openInspector({
        kind: "conversation-profile",
        target: { accountId, peerAccountId: intent.accountId },
        origin: "command-shortcut",
      });
      return;
    case "open-message":
      executeMessagesContactIntent(accountId, intent.accountId, navigate);
      return;
    case "open-device":
      void navigate(buildProductRoute({ kind: "devices" }), { state });
      void openInspector({
        kind: "device-detail",
        target: {
          deviceId: intent.deviceId,
          deviceGeneration: intent.deviceGeneration,
        },
        origin: "command-shortcut",
      });
      return;
    case "open-activity":
      void navigate(buildProductRoute({ kind: "activity" }), { state });
      return;
    case "add-person":
      if (intent.code !== null) {
        setFriendRequestPrefill(accountId, intent.code);
      }
      void navigate(buildProductRoute({ kind: "people" }), { state });
      void openModal({
        kind: "friend-request",
        target: { accountId },
        origin: "command-shortcut",
      });
      return;
    case "resume-backup":
    case "open-recovery":
      return;
  }
}
