import type { AppSnapshot } from "../../bridge/backend";
import type { FeedbackNotice } from "./feedbackModel";

export function canonicalFeedbackResolved(
  notice: FeedbackNotice,
  snapshot: AppSnapshot,
): boolean {
  if (
    notice.policy.dismissal !==
      "explicit-or-canonical-resolution" ||
    snapshot.account.state !== "ready" ||
    snapshot.account.accountId !== notice.owner.accountId
  ) {
    return false;
  }

  if (notice.message === "profile-refresh-pending") {
    return (
      (snapshot.account.profile?.revision ?? 0) >
      notice.owner.generation
    );
  }

  if (
    notice.message !== "device-revoke-committed-degraded" ||
    notice.retry?.kind !== "refresh-snapshot" ||
    notice.retry.target.accountId !== notice.owner.accountId ||
    snapshot.revision < notice.retry.target.generation
  ) {
    return false;
  }

  return snapshot.account.devices.items.some(
    (device) =>
      device.deviceId === notice.owner.targetId &&
      device.deviceGeneration === notice.owner.generation &&
      device.status === "revoked",
  );
}
