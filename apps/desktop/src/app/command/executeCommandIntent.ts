import type { NavigateFunction } from "react-router";

import {
  buildProductRoute,
  buildSettingsRoute,
  buildSpaceChannelRoute,
  buildSpaceRoute,
  productLocationState,
} from "../router/routeDescriptors";
import type {
  InspectorDescriptor,
  ModalDescriptor,
} from "../../state/utility/utilityStore";
import type { ExperienceId } from "../../shared/theme/experiences";
import type { CommandIntent } from "./types";
import { executeMessagesContactIntent } from "../targets/messagesContactHandoff";
import { setFriendRequestPrefill } from "../open-intents/friendRequestPrefill";

/**
 * What the palette's shell-level intents run through (the shell's travel,
 * voice, appearance and dialog actions). Without them a Space or channel
 * opens by plain navigation and the shell-only intents do nothing.
 */
export interface CommandActions {
  /** Travels with the Space portal (design-system 5.3). */
  openSpace(spaceId: string, channelId: string | null): void;
  /** Opens a conversation with the peer portal (5.3.7). */
  openConversation(peerAccountId: string): void;
  joinVoice(spaceId: string, channelId: string): void;
  leaveVoice(): void;
  toggleMute(): void;
  switchExperience(experience: ExperienceId): void;
  openShortcuts(): void;
}

export function executeCommandIntent(
  intent: CommandIntent,
  accountId: string,
  navigate: NavigateFunction,
  openInspector: (descriptor: InspectorDescriptor) => boolean,
  openModal: (descriptor: ModalDescriptor) => boolean,
  actions?: CommandActions,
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
      if (actions !== undefined) actions.openConversation(intent.accountId);
      else executeMessagesContactIntent(accountId, intent.accountId, navigate);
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
    case "open-space":
      if (actions !== undefined) actions.openSpace(intent.spaceId, null);
      else void navigate(buildSpaceRoute(intent.spaceId), { state });
      return;
    case "open-channel":
      if (actions !== undefined) actions.openSpace(intent.spaceId, intent.channelId);
      else void navigate(buildSpaceChannelRoute(intent.spaceId, intent.channelId), { state });
      return;
    case "join-voice":
      actions?.joinVoice(intent.spaceId, intent.channelId);
      return;
    case "leave-voice":
      actions?.leaveVoice();
      return;
    case "toggle-mute":
      actions?.toggleMute();
      return;
    case "switch-experience":
      actions?.switchExperience(intent.experience);
      return;
    case "open-shortcuts":
      actions?.openShortcuts();
      return;
  }
}
