import type { AppSnapshot } from "../../../bridge/backend";

export interface FinalizationStatusModel {
  identity: "ready";
  device: "secured" | "attention";
  storage: "ready" | "degraded" | "unavailable";
  network: AppSnapshot["backend"]["network"]["state"];
}

export function deriveFinalizationStatus(
  snapshot: AppSnapshot,
): FinalizationStatusModel | null {
  if (snapshot.account.state !== "ready") {
    return null;
  }

  const account = snapshot.account;
  const localDevice = account.devices.items.find(
    (device) =>
      device.isLocal &&
      device.deviceId === account.deviceId &&
      device.deviceGeneration === account.deviceGeneration,
  );

  return {
    identity: "ready",
    device: localDevice?.status === "active" ? "secured" : "attention",
    storage: !snapshot.backend.storeOpen
      ? "unavailable"
      : snapshot.backend.contentStorageDegraded
        ? "degraded"
        : "ready",
    network: snapshot.backend.network.state,
  };
}
