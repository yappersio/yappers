import {
  commandErrorCode,
  deleteDeviceMessages,
  getAppSnapshot,
  revokeDevice,
  type AppSnapshot,
  type DeviceCleanupWindowMs,
  type DeviceRevokeResponse,
  type DeviceSnapshot,
} from "../../bridge/backend";
import { uiSound } from "../../app/sounds/uiSounds";
import type { MessageCatalog } from "../../i18n/types";
import type { ConfirmActionResult, ConfirmRequest } from "../../shared/ui/overlay/confirmQueue";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { feedbackStore } from "../../state/utility/feedbackStore";
import {
  deviceTargetKey,
  findProjectedDevice,
  projectReadyDevices,
  type DeviceTarget,
} from "./deviceModel";
import { revokeProjectionDegraded, revokeResponseMatchesTarget } from "./governanceModel";

/**
 * The cleanup the person picked in the revoke dialog, read by the action when it runs: the window
 * (null: none) and, once the revocation went through, how many messages were deleted (null: none
 * were asked for, or the cleanup did not finish).
 */
export interface DeviceCleanupChoice {
  windowMs: DeviceCleanupWindowMs | null;
  deleted: number | null;
  /** The backend code when the deletion did not run, so the flow can say why. */
  error: string | null;
}

/** What one revocation needs from the app around it. */
export interface DeviceRevokeContext {
  accountId: string;
  target: DeviceTarget;
  /** The device as the person reads it ("Device 3fa9c2"). */
  name: string;
  /** The device is pending: it never finished pairing, so the dialog says "Remove" (the same
   * revocation). */
  pending?: boolean;
  text: MessageCatalog["devices"];
  /** Set for an active device: the dialog's cleanup choice, read when the action runs. */
  cleanup?: DeviceCleanupChoice;
  /** Hands a newer snapshot to the canonical store. */
  onSnapshot(snapshot: AppSnapshot): void;
  /** The app password the person entered, when one is set. */
  rootPassword?: string;
}

/**
 * The confirmation a device's revocation needs (design-system 7.5, 10.15), as a request for the
 * confirmation service: it names the device and says what the device loses. `revokeDeviceAction`
 * runs while the dialog stays open and busy, and a refusal shows in its feedback line; the dialog
 * closes on its own if the device stops being an active one meanwhile.
 */
export function deviceRevokeRequest(
  context: DeviceRevokeContext,
): ConfirmRequest<DeviceRevokeResponse> {
  const { accountId, target, name, text } = context;
  const remove = context.pending === true;
  return {
    title: remove ? text.removeConfirmTitle(name) : text.revokeConfirmTitle(name),
    description: remove ? text.removeConfirmDescription : text.revokeConfirmDescription,
    confirmLabel: remove ? text.removeDevice : text.revokeDevice,
    tone: "danger",
    target: {
      key: `revoke:${deviceTargetKey(target)}`,
      isCurrent: () => {
        const status = liveDevice(accountId, target)?.status;
        return status === "active" || status === "pending";
      },
    },
    action: () => revokeDeviceAction(context),
  };
}

/**
 * Revokes the device, then brings the app's view up to date: the answer's snapshot, else a fresh
 * one. A committed revocation whose refresh fell short still succeeds, and says so in a
 * persistent notice (the entity's, and the account's when the network refresh failed).
 */
export async function revokeDeviceAction({
  accountId,
  target,
  text,
  cleanup,
  onSnapshot,
  rootPassword,
}: DeviceRevokeContext): Promise<ConfirmActionResult<DeviceRevokeResponse>> {
  try {
    const response = await revokeDevice(
      target.deviceId,
      target.deviceGeneration,
      rootPassword,
    );
    if (!revokeResponseMatchesTarget(response, target)) {
      return { ok: false, message: text.error("device_response_target_mismatch") };
    }
    let freshSnapshotFailed = false;
    if (response.snapshot !== null) {
      onSnapshot(response.snapshot);
    } else {
      try {
        const snapshot = await getAppSnapshot();
        if (snapshot.account.state !== "ready" || snapshot.account.accountId !== accountId) {
          freshSnapshotFailed = true;
        } else {
          onSnapshot(snapshot);
        }
      } catch {
        freshSnapshotFailed = true;
      }
    }
    if (revokeProjectionDegraded(response, freshSnapshotFailed)) {
      feedbackStore.getState().publish(
        {
          owner: {
            accountId,
            surface: "device",
            targetId: response.deviceId,
            generation: response.deviceGeneration,
          },
          placement: "entity",
          tone: "degraded",
          message: "device-revoke-committed-degraded",
          code: "device_revoke_refresh_degraded",
          retry: {
            kind: "refresh-snapshot",
            target: { accountId, generation: response.revision },
          },
          policy: { durability: "persistent", dismissal: "explicit-or-canonical-resolution" },
        },
        text.revokeCommittedDegraded,
      );
    }
    if (response.networkRefreshFailed) {
      feedbackStore.getState().publish(
        {
          owner: {
            accountId,
            surface: "account",
            targetId: "device-network-refresh",
            generation: response.revision,
          },
          placement: "account",
          tone: "degraded",
          message: "device-network-refresh-degraded",
          code: "device_network_refresh_degraded",
          retry: null,
          policy: { durability: "transient", dismissal: "explicit-or-expiry" },
        },
        text.revokeCommittedDegraded,
      );
    }
    if (cleanup?.windowMs != null) {
      // The revocation is committed; a cleanup that fails reports its own code and no count.
      try {
        cleanup.deleted = await deleteDeviceMessages(
          target.deviceId,
          target.deviceGeneration,
          cleanup.windowMs,
        );
      } catch (error) {
        cleanup.deleted = null;
        cleanup.error = commandErrorCode(error);
      }
    }
    uiSound("deleted");
    return { ok: true, value: response };
  } catch (error) {
    return { ok: false, message: text.error(commandErrorCode(error)) };
  }
}

/** The device as the latest canonical snapshot has it (a confirmation's stale guard). */
function liveDevice(accountId: string, target: DeviceTarget): DeviceSnapshot | null {
  const load = canonicalStore.getState().loadState;
  if (load.kind !== "ready" || load.snapshot.account.state !== "ready") return null;
  if (load.snapshot.account.accountId !== accountId) return null;
  const projection = projectReadyDevices(load.snapshot.account);
  return projection === null ? null : findProjectedDevice(projection, target);
}
