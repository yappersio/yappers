// The coarse network state (design-system 9.4): the one mapping from the
// snapshot's network state to what the status pill may say. It names the
// local service state only; it never infers peer presence or delivery.

import type { AppSnapshot } from "../../bridge/backend";

export type CoarseNetworkDescriptor = {
  tone: "running" | "pending" | "unavailable";
  title:
    | "networkServiceRunning"
    | "networkServiceStarting"
    | "networkWaitingForAccount"
    | "networkNotConfigured"
    | "networkServiceError"
    | "networkServiceStopped";
  detail: "peerPresenceNotInferred" | "durableOutboxPreserved";
};

export function coarseNetworkState(
  state: AppSnapshot["backend"]["network"]["state"],
): CoarseNetworkDescriptor {
  switch (state) {
    case "ready":
      return {
        tone: "running",
        title: "networkServiceRunning",
        detail: "peerPresenceNotInferred",
      };
    case "starting":
      return {
        tone: "pending",
        title: "networkServiceStarting",
        detail: "durableOutboxPreserved",
      };
    case "waiting_for_account":
      return {
        tone: "pending",
        title: "networkWaitingForAccount",
        detail: "durableOutboxPreserved",
      };
    case "unconfigured":
      return {
        tone: "unavailable",
        title: "networkNotConfigured",
        detail: "durableOutboxPreserved",
      };
    case "error":
      return {
        tone: "unavailable",
        title: "networkServiceError",
        detail: "durableOutboxPreserved",
      };
    case "stopped":
      return {
        tone: "unavailable",
        title: "networkServiceStopped",
        detail: "durableOutboxPreserved",
      };
  }
}
