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
