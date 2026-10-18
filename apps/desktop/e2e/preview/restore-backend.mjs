// Mocks the restore step (#32/#34) and the message clock notice (#37): `restore_backup_search`,
// `skip_restore_backup_search`, `confirm_restore_backup`, `restore_device_review`,
// `remove_devices`, `keep_unused_device` and `message_clock_notice`. The URL picks where the device
// starts:
//
//   ?restore=searching|found|needs_unlock|installed|confirm   the backup search's state (none without)
//   ?unusedDevices=1                                          the laptop is unused (the strip shows)
//   ?clockOffset=<ms>                                         this device's clock is off by that much
//
// `window.__HUB_PREVIEW__.restore.set(kind)` moves the search on (a walk's "the friend answered").

const DAY_MS = 24 * 60 * 60 * 1_000;
const COMMANDS = [
  "restore_backup_search",
  "skip_restore_backup_search",
  "confirm_restore_backup",
  "restore_device_review",
  "remove_devices",
  "keep_unused_device",
  "message_clock_notice",
];

export function readRestoreParams(search) {
  const params = new URLSearchParams(search);
  const offset = Number(params.get("clockOffset"));
  return {
    restore: params.get("restore"),
    unusedDevices: params.get("unusedDevices") === "1",
    clockOffsetMs: params.has("clockOffset") && Number.isFinite(offset) ? offset : null,
  };
}

/** Marks the world's laptop unused before the shell mock copies the snapshot. */
export function applyRestoreParams(world, params) {
  if (!params.unusedDevices) return;
  for (const device of world.snapshot?.account?.devices?.items ?? []) {
    if (!device.isLocal && device.status === "active") {
      device.unused = true;
      device.lastActiveAtMs = Date.now() - 20 * DAY_MS;
    }
  }
}

function statusOf(kind) {
  switch (kind) {
    case "searching": return { kind: "searching", untilMs: Date.now() + 7 * DAY_MS, foreground: true };
    case "found": return { kind: "found", version: "7" };
    case "needs_unlock": return { kind: "needs_unlock" };
    case "installed":
      return { kind: "installed", version: "7", contacts: 6, spaces: 4, ciphertextHash: null, preferences: null, settingsSkipped: [] };
    case "confirm":
      return { kind: "confirm_install", holderAccount: "9c8f425a".repeat(8), holderName: "Kenji Sato", version: "7", foundAtMs: Date.now() - 3 * 3_600_000 };
    case "ended": return { kind: "ended", installed: false };
    default: return { kind: "none" };
  }
}

export function createRestoreBackend({ params, world, revoke }) {
  let status = statusOf(params.restore);
  const kept = new Set();
  const others = () => (world.snapshot?.account?.devices?.items ?? []).filter((device) => !device.isLocal && device.status !== "revoked");
  return {
    handles: (command) => COMMANDS.includes(command),
    set(kind) { status = statusOf(kind); },
    async invoke(command, args) {
      switch (command) {
        case "restore_backup_search": return structuredClone(status);
        case "skip_restore_backup_search": status = statusOf("ended"); return null;
        case "confirm_restore_backup": status = args.install ? statusOf("installed") : statusOf("ended"); return structuredClone(status);
        case "restore_device_review":
          return others().map((device, index) => ({
            deviceId: device.deviceId, deviceGeneration: device.deviceGeneration,
            name: device.name ?? (index === 0 ? "DENIZ-LAPTOP" : null), platform: device.platform ?? (index === 0 ? "windows" : "android"),
            lastSeenMs: index === 0 ? Date.now() - 20 * DAY_MS : null, unused: true, inactive: false,
          }));
        case "remove_devices": {
          let last = null;
          for (const device of args.devices) last = await revoke(device.deviceId, device.deviceGeneration);
          return { revision: last?.revision ?? 0, snapshot: last?.snapshot ?? null, removed: args.devices.length, incomplete: false };
        }
        case "keep_unused_device": kept.add(args.deviceId); return Date.now() + 30 * DAY_MS;
        case "message_clock_notice": return params.clockOffsetMs;
        default: throw { code: "preview_unknown_command" };
      }
    },
  };
}
