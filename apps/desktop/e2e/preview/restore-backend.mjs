// Mocks the restore step (#32/#34), the ask of a trusted friend (#59), its merge on a working device
// (owner request 2026-11-06) and the message clock notice (#37): `restore_backup_search`,
// `skip_restore_backup_search`, `confirm_restore_backup`, `ask_friend_for_restore_backup`,
// `merge_friend_backup`, `decline_friend_backup`, `restore_backup_available`,
// `restore_device_review`, `remove_devices`, `keep_unused_device`, `message_clock_notice`,
// `restore_answered_friends` and `decide_restore_answered_friends`. The URL picks where the device
// starts:
//
//   ?restore=searching|found|needs_unlock|installed|confirm|confirm_unread|confirm_older|asking
//                                     the backup search's state (none without)
//   ?answered=1                       two holders answered the restore as friends (RT-2)
//   ?restoreAsk=<outcome>             the device was restored from its words, and an ask of a friend
//                                     ends with that outcome (installed, no_copy, unreachable,
//                                     needs_unlock, invalid_code)
//   ?backupMerge=review|nothing       a working device: an ask of a friend reviews the copy, which
//                                     adds two friends, two Spaces and a setting (review) or
//                                     nothing (nothing)
//   ?askPhaseMs=<ms>                  how long each ask phase lasts (1200 by default)
//   ?unusedDevices=1                  the laptop is unused (the strip shows)
//   ?deviceRemoval=<state>            the laptop is being removed, or its removal failed
//   ?clockOffset=<ms>                 this device's clock is off by that much
//
// `window.__HUB_PREVIEW__.restore.set(kind)` moves the search on (a walk's "the friend answered").

const DAY_MS = 24 * 60 * 60 * 1_000;
const COMMANDS = [
  "restore_backup_search",
  "skip_restore_backup_search",
  "confirm_restore_backup",
  "ask_friend_for_restore_backup",
  "merge_friend_backup",
  "decline_friend_backup",
  "restore_backup_available",
  "restore_device_review",
  "remove_devices",
  "keep_unused_device",
  "message_clock_notice",
  "restore_answered_friends",
  "decide_restore_answered_friends",
];

export function readRestoreParams(search) {
  const params = new URLSearchParams(search);
  const offset = Number(params.get("clockOffset"));
  const phaseMs = Number(params.get("askPhaseMs"));
  return {
    restore: params.get("restore"),
    restoreAsk: params.get("restoreAsk"),
    backupMerge: params.get("backupMerge"),
    askPhaseMs: params.has("askPhaseMs") && Number.isFinite(phaseMs) ? phaseMs : 1_200,
    unusedDevices: params.get("unusedDevices") === "1",
    deviceRemoval: params.get("deviceRemoval") === "removing" || params.get("deviceRemoval") === "publishing" ||
      params.get("deviceRemoval") === "failed" ? params.get("deviceRemoval") : null,
    clockOffsetMs: params.has("clockOffset") && Number.isFinite(offset) ? offset : null,
    answered: params.get("answered") === "1",
  };
}

/** Marks the world's laptop unused before the shell mock copies the snapshot. */
export function applyRestoreParams(world, params) {
  if (!params.unusedDevices && params.deviceRemoval === null) return;
  for (const device of world.snapshot?.account?.devices?.items ?? []) {
    if (!device.isLocal && device.status === "active") {
      if (params.unusedDevices) {
        device.unused = true;
        device.lastActiveAtMs = Date.now() - 20 * DAY_MS;
      }
      if (params.deviceRemoval !== null) device.removal = params.deviceRemoval;
    }
  }
}

/** What the friend's copy would add on a working device (`?backupMerge`). */
function mergeReview(kind, holderName) {
  const adds = kind !== "nothing";
  return {
    holderName, createdAtMs: Date.now() - 2 * DAY_MS,
    friends: adds ? ["Mara Lindqvist", "Tom\u00e1s Ortega"] : [],
    spaces: adds ? ["Night Market", "Book club"] : [],
    settings: adds ? 1 : 0,
    documents: [],
  };
}

function statusOf(kind) {
  switch (kind) {
    case "searching": return { kind: "searching", untilMs: Date.now() + 7 * DAY_MS, foreground: true };
    case "found": return { kind: "found", version: "7" };
    case "needs_unlock": return { kind: "needs_unlock" };
    case "installed":
      return { kind: "installed", version: "7", contacts: 6, contactsWaiting: 0, contactsFailed: 0, spaces: 4, recordsLeft: 0, ciphertextHash: null,
        preferences: null, settingsSkipped: [] };
    case "confirm":
      return { kind: "confirm_install", holderAccount: "9c8f425a".repeat(8), holderName: "Kenji Sato", version: "7", foundAtMs: Date.now() - 3 * 3_600_000,
        preview: { createdAtMs: Date.now() - 2 * DAY_MS, contacts: 6, spaces: 4 }, newerKnown: null };
    case "confirm_unread":
      return { kind: "confirm_install", holderAccount: "9c8f425a".repeat(8), holderName: null, version: "7", foundAtMs: Date.now() - 3 * 3_600_000, preview: null,
        newerKnown: null };
    case "confirm_older":
      return { kind: "confirm_install", holderAccount: "9c8f425a".repeat(8), holderName: "Kenji Sato", version: "7", foundAtMs: Date.now() - 3 * 3_600_000,
        preview: { createdAtMs: Date.now() - 40 * DAY_MS, contacts: 3, spaces: 1 }, newerKnown: "9" };
    case "asking": return { kind: "asking", holderName: "Kenji Sato", phase: "connecting" };
    case "ended": return { kind: "ended", installed: false };
    default: return { kind: "none" };
  }
}

export function createRestoreBackend({ params, world, revoke }) {
  let status = statusOf(params.restore);
  let nextOffer = 0n;
  let pendingOfferId = null;
  const kept = new Set();
  let answered = params.answered
    ? [{ accountId: "5b1e07c2".repeat(8), name: "Kenji Sato" }, { accountId: "e43a9d10".repeat(8), name: null }]
    : [];
  const others = () => (world.snapshot?.account?.devices?.items ?? []).filter((device) => !device.isLocal && device.status !== "revoked");
  return {
    handles: (command) => COMMANDS.includes(command),
    set(kind) { status = statusOf(kind); },
    async invoke(command, args) {
      switch (command) {
        case "restore_backup_search": return structuredClone(status);
        case "skip_restore_backup_search": status = statusOf("ended"); return null;
        case "confirm_restore_backup": status = args.install ? statusOf("installed") : statusOf("ended"); return structuredClone(status);
        case "restore_backup_available": return params.restoreAsk !== null;
        case "ask_friend_for_restore_backup": {
          const before = status;
          const friend = (world.snapshot?.account?.contacts ?? []).find((contact) => contact.accountId === args.accountId);
          const holderName = args.code !== undefined ? "Kenji Sato" : (friend?.profile?.displayName ?? null);
          if (params.backupMerge !== null) {
            await new Promise((resolve) => setTimeout(resolve, params.askPhaseMs));
            pendingOfferId = (++nextOffer).toString(16).padStart(64, "0");
            return { outcome: "review", status: structuredClone(status), review: mergeReview(params.backupMerge, holderName), offerId: pendingOfferId };
          }
          const outcome = params.restoreAsk ?? "installed";
          const phases = outcome === "installed" || outcome === "needs_unlock" ? ["connecting", "found", "restoring"] : ["connecting"];
          for (const phase of phases) {
            status = { kind: "asking", holderName, phase };
            await new Promise((resolve) => setTimeout(resolve, params.askPhaseMs));
          }
          status = outcome === "installed" ? statusOf("installed") : outcome === "needs_unlock" ? statusOf("needs_unlock") : before;
          return { outcome, status: structuredClone(status), review: null, offerId: null };
        }
        case "merge_friend_backup":
        case "decline_friend_backup": {
          if (pendingOfferId === null || args?.offerId !== pendingOfferId) {
            throw { code: "account_import_selection_changed" };
          }
          pendingOfferId = null;
          if (command === "decline_friend_backup") return null;
          await new Promise((resolve) => setTimeout(resolve, params.askPhaseMs));
          return { contacts: 1, contactsWaiting: 1, contactsFailed: 0, spaces: 2, settings: 1,
            preferences: { language: "en", theme: "system", documents: [] }, settingsSkipped: [] };
        }
        case "restore_device_review":
          return others().map((device, index) => ({
            deviceId: device.deviceId, deviceGeneration: device.deviceGeneration,
            name: device.name ?? (index === 0 ? "DENIZ-LAPTOP" : null), platform: device.platform ?? (index === 0 ? "windows" : "android"),
            lastSeenMs: index === 0 ? Date.now() - 20 * DAY_MS : null, unused: true, inactive: false,
          }));
        case "remove_devices": {
          let last = null;
          for (const device of args.devices) last = await revoke(device.deviceId, device.deviceGeneration);
          return { revision: last?.revision ?? 0, snapshot: last?.snapshot ?? null, removed: args.devices.length, pending: 0, incomplete: false };
        }
        case "keep_unused_device": kept.add(args.deviceId); return Date.now() + 30 * DAY_MS;
        case "message_clock_notice": return params.clockOffsetMs;
        case "restore_answered_friends": return structuredClone(answered);
        case "decide_restore_answered_friends": answered = []; return null;
        default: throw { code: "preview_unknown_command" };
      }
    },
  };
}
