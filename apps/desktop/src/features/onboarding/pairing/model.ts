import type {
  ApprovedPairingResponse,
  PairingFailure,
} from "../../../bridge/backend";

export function pairingFailureCode(reason: PairingFailure): string {
  return reason;
}

export function pairingSecondsLeft(
  expiresAtMs: number,
  nowMs: number,
): number {
  if (!Number.isFinite(expiresAtMs) || !Number.isFinite(nowMs)) {
    return 0;
  }
  return Math.max(0, Math.ceil((expiresAtMs - nowMs) / 1_000));
}

export function formatPairingCountdown(seconds: number): string {
  const bounded = Math.max(0, Math.floor(seconds));
  const minutes = Math.floor(bounded / 60);
  return `${minutes}:${String(bounded % 60).padStart(2, "0")}`;
}

export type PairingExpiryAnnouncement =
  | "one_minute"
  | "thirty_seconds"
  | "ten_seconds"
  | "expired";

export function pairingExpiryAnnouncement(
  seconds: number,
): PairingExpiryAnnouncement | null {
  if (seconds <= 0) return "expired";
  if (seconds <= 10) return "ten_seconds";
  if (seconds <= 30) return "thirty_seconds";
  if (seconds <= 60) return "one_minute";
  return null;
}

export interface ApprovedPairingDevice {
  deviceId: string;
  deviceGeneration: number;
  presentInSnapshot: boolean;
}

export function approvedPairingDevice(
  response: ApprovedPairingResponse,
): ApprovedPairingDevice {
  const account = response.snapshot.account;
  const presentInSnapshot =
    account.state === "ready" &&
    account.devices.items.some(
      (device) =>
        device.deviceId === response.pairedDeviceId &&
        device.deviceGeneration === response.pairedDeviceGeneration,
    );
  return {
    deviceId: response.pairedDeviceId,
    deviceGeneration: response.pairedDeviceGeneration,
    presentInSnapshot,
  };
}
