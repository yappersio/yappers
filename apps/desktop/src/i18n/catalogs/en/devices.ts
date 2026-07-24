import type { DeviceSnapshot } from "../../../bridge/backend";

export const deviceMessages = {
  title: "Devices",
  activeDevices: (count: number) => `${count} active devices`,
  pairDevice: "Pair device",
  manageWithSeed: "Manage with seed",
  localDevice: "This device",
  deviceName: (shortDeviceId: string) => `Device ${shortDeviceId}`,
  revokeAccess: "Revoke access",
  enableAdmin: "Enable administration",
  enableAdminSubtitle: "Enter this account's seed words",
  seedWords: "Seed words",
  pairNewDevice: "Pair new device",
  pairNewDeviceSubtitle: "Enter the pairing code shown on the new device",
  pairingCode: "Pairing code",
  pair: "Pair",
  adminEnabled: "Administration enabled on this device.",
  pairingStarted: (shortDeviceId: string, generation: number) =>
    `Device ${shortDeviceId}, generation ${generation}, authorized. Sync started.`,
  pairingStartedRefreshPending: (
    shortDeviceId: string,
    generation: number,
  ) =>
    `Device ${shortDeviceId}, generation ${generation}, authorized. Device list refresh is pending.`,
  revokeConfirmation: (name: string) =>
    `${name} will be permanently revoked. Unsynced changes from it will be rejected and cannot be recovered. Make sure your devices are synced. Continue?`,
  revoked: "Device revoked.",
  revokedLocalRefreshFailed:
    "Device revoked. The local view could not refresh; restart the app.",
  revokedNetworkRefreshFailed:
    "Device revoked. The change will propagate when the network reconnects.",
  status: (status: DeviceSnapshot["status"]): string => {
    switch (status) {
      case "active":
        return "Active";
      case "revoked":
        return "Revoked";
      case "conflict":
        return "Conflict";
      case "inactive":
        return "Inactive";
    }
  },
  error: (code: string): string => {
    switch (code) {
      case "invalid_pairing_code":
        return "Pairing code is invalid.";
      case "pairing_code_too_long":
        return "Pairing code is too long.";
      case "pairing_unavailable":
        return "Connection is not ready for pairing.";
      case "pairing_approval_failed":
        return "Device could not be authorized.";
      case "device_admin_required":
        return "A device holding the seed is required.";
      case "device_admin_unavailable":
        return "The local seed vault could not be opened. Check the data directory and Windows session.";
      case "root_seed_mismatch":
        return "This seed belongs to another account.";
      case "invalid_seed_phrase":
        return "Seed words are invalid.";
      case "seed_input_too_long":
        return "Seed input is too long.";
      case "device_generation_not_active":
        return "This device generation is no longer active.";
      case "cannot_revoke_local_device":
        return "You cannot revoke the device you are currently using here.";
      default:
        return "Device action could not be completed.";
    }
  },
} as const;
