// #32/#34: the pure rules of the restore step and the unused-device strip.

import type {
  BackupMergeReview, DeviceSnapshot, OwnDeviceReview, RestoreAskPhase, RestoreBackupSearch, RestoreCopyKey, RestoreSource,
} from "../../bridge/backend";
import { friendCodeToLookUp } from "../people/friendCodePreview";
import { parseInviteInput } from "../shortCodes/shortCode";
import { accountSessionStorage } from "../../shared/storage/scopedStorage";

export function restoreCopyIdentity(key: RestoreCopyKey): string {
  return [key.owner, key.version, key.authorDeviceId, key.authorGeneration, key.ciphertextHash].join(":");
}

type RestoreDisposition = "deferred" | "finished";
const decisionStorageKey = (key: RestoreCopyKey) => `hub.restore.decision.v1.${restoreCopyIdentity(key)}`;

export function restoreDisposition(key: RestoreCopyKey, storage: Pick<Storage, "getItem"> = accountSessionStorage): RestoreDisposition | null {
  try {
    const saved = storage.getItem(decisionStorageKey(key));
    return saved === "deferred" || saved === "finished" ? saved : null;
  } catch {
    return null;
  }
}

export function rememberRestoreDisposition(key: RestoreCopyKey, decision: RestoreDisposition, storage: Pick<Storage, "setItem"> = accountSessionStorage): void {
  try {
    storage.setItem(decisionStorageKey(key), decision);
  } catch {
    // The current window still keeps the decision if storage is unavailable.
  }
}

/** Statuses with an exact, outstanding action. A counter-only Found is progress. */
export function pendingRestoreCopy(status: RestoreBackupSearch | null): RestoreCopyKey | null {
  if (status?.kind === "installed") return status.key;
  if (status?.kind === "confirm_install" || status?.kind === "needs_unlock") {
    return status.action.kind === "install" ? status.action.key : null;
  }
  return null;
}

export function restoreDecisionView(status: RestoreBackupSearch | null, handled: boolean): "review" | "finish" | null {
  if (handled) return null;
  if (status?.kind === "confirm_install") return "review";
  if (status?.kind === "installed" && status.key !== null) return "finish";
  return null;
}

/** Whether a foreground restore still has something to wait for or decide. */
export function restoreStepHolds(status: RestoreBackupSearch | null, handled = false): boolean {
  if (status === null) return false;
  switch (status.kind) {
    case "searching":
      return status.foreground && !status.deviceSynced;
    case "found":
      return true;
    case "needs_unlock":
      return status.action.kind === "install" && !handled;
    case "confirm_install":
    case "installed":
      return restoreDecisionView(status, handled) !== null;
    default:
      return false;
  }
}

/** Invalidate in-flight reads when an action, a newer read or an account change supersedes them. */
export function restoreReadGuard(currentAccount: () => boolean) {
  let revision = 0;
  return {
    read() {
      const own = ++revision;
      return () => own === revision && currentAccount();
    },
    supersede() { revision += 1; },
  };
}

export type RestorePhase = "idle" | "backup" | "devices" | "done";

/** How often the restore step reads the search's state while it shows. */
export const RESTORE_STEP_POLL_MS = 2_000;
/** #59: how often the search's state is read while a direct ask of a friend runs. */
export const RESTORE_ASK_POLL_MS = 1_000;

/**
 * G7-03: how often the restore owner reads the search's state on its own, or null for never. Every
 * change of the search publishes an account invalidation, which reads it too; this only keeps the
 * restore step's progress fresh while it shows a search still running.
 */
export function restorePollMs(phase: RestorePhase, status: RestoreBackupSearch | null, asking = false): number | null {
  // #59: a direct ask's phases come only from these reads.
  if (asking) return RESTORE_ASK_POLL_MS;
  if (phase !== "backup" || status === null) return null;
  switch (status.kind) {
    case "searching":
    case "found":
    case "needs_unlock":
    case "asking":
      return RESTORE_STEP_POLL_MS;
    default:
      return null;
  }
}

/**
 * G1-01: runs `read` one at a time. A call while one runs gets one more run after it, never a
 * second at once, so an older answer can never land after a newer one. A failed run ends quietly.
 */
export function coalescedReads(read: () => Promise<void>): () => Promise<void> {
  let running: Promise<void> | null = null;
  let again = false;
  return () => {
    if (running !== null) {
      again = true;
      return running;
    }
    running = (async () => {
      try {
        do {
          again = false;
          try {
            await read();
          } catch {
            // The next call or invalidation reads again.
          }
        } while (again);
      } finally {
        running = null;
      }
    })();
    return running;
  };
}

/** The account's other devices the Home strip names: unused for 14 days, not removed, not already being removed. */
export function unusedDevices(devices: readonly DeviceSnapshot[]): DeviceSnapshot[] {
  return devices.filter((device) =>
    !device.isLocal && device.status !== "revoked" && device.unused === true && device.removal == null);
}

/** The account's other devices the restore step's review names: unused or unseen since this restore. */
export function restoreReviewDevices(devices: readonly DeviceSnapshot[]): DeviceSnapshot[] {
  return devices.filter((device) =>
    !device.isLocal && device.status !== "revoked" && device.removal == null &&
    (device.unused === true || device.unseenSinceRestore === true));
}

const deviceKey = (device: { deviceId: string; deviceGeneration: number }) => `${device.deviceId}:${device.deviceGeneration}`;

/** Explicit checkbox choices, keyed by device and generation; automatic choices stay derived from live flags. */
export type RestoreChoices = ReadonlyMap<string, boolean>;

/**
 * #66: the review rows the live device list still names for the restore step's review (same device
 * and generation): unused or unseen since the restore. The "Remove unused devices" notice warns
 * only while one exists; the Home strip reads only `unused` and never this signal.
 */
export function unusedReviewRows(review: readonly OwnDeviceReview[], live: readonly DeviceSnapshot[]): OwnDeviceReview[] {
  const removal = new Map(live.map((device) => [deviceKey(device), device.removal ?? null]));
  return liveReviewRows(review, live).filter((device) =>
    (removal.get(deviceKey(device)) ?? null) === null && (device.unused || device.unseenSinceRestore));
}

/**
 * Whether the live projection's evidence about a device is at least as fresh as the native review
 * row's. Native review reads the RAM contact history directly, so a just-reconnected device can
 * be fresher than the last account snapshot; a newer snapshot later supersedes that evidence.
 */
function liveEvidenceIsFresher(device: OwnDeviceReview, live: DeviceSnapshot): boolean {
  if (live.lastActiveAtMs === null) return device.lastSeenMs === null;
  if (device.lastSeenMs === null) return true;
  return live.lastActiveAtMs >= device.lastSeenMs;
}

/**
 * #66/#84: the review rows still on the account: a removed (revoked) or missing device goes, one
 * whose removal failed stays for a retry. Facts and flags come from the fresher of the native
 * review row and the latest matching live device and generation, so a fresh native observation is
 * preserved over a stale snapshot until a newer projection supersedes it. `null` (no live list
 * yet) keeps every row as reviewed.
 */
export function liveReviewRows(review: readonly OwnDeviceReview[], live: readonly DeviceSnapshot[] | null): OwnDeviceReview[] {
  if (live === null) return [...review];
  const rows = new Map(live.map((device) => [deviceKey(device), device]));
  return review.flatMap((device) => {
    const row = rows.get(deviceKey(device));
    if (row === undefined || row.status === "revoked") return [];
    if (!liveEvidenceIsFresher(device, row)) return [device];
    // On tied contact times (including two unknown times) a cleared flag wins, so a fresh
    // "I still use it" or restored observation is not undone by a cached warning.
    const tied = device.lastSeenMs === row.lastActiveAtMs;
    return [{
      ...device,
      name: row.name,
      platform: row.platform,
      lastSeenMs: row.lastActiveAtMs,
      unused: tied ? device.unused && row.unused : row.unused,
      unseenSinceRestore: tied ? device.unseenSinceRestore && row.unseenSinceRestore : row.unseenSinceRestore,
      inactive: tied ? device.inactive && row.inactive : row.inactive,
    }];
  });
}

/** Whether a review row is checked now: the explicit choice if any, else its latest automatic flag. */
export function reviewDeviceSelected(device: OwnDeviceReview, choices: RestoreChoices): boolean {
  return choices.get(deviceKey(device)) ?? (device.unused || device.unseenSinceRestore);
}

/** Records one explicit checkbox choice, dropping the override once it matches the automatic state. */
export function withReviewChoice(choices: RestoreChoices, device: OwnDeviceReview, checked: boolean): Map<string, boolean> {
  const next = new Map(choices);
  const key = deviceKey(device);
  if (checked === (device.unused || device.unseenSinceRestore)) next.delete(key);
  else next.set(key, checked);
  return next;
}

/**
 * The rows a removal would target now, rechecked against the latest live list: still present,
 * not already being removed, and either explicitly chosen or automatically flagged by live facts.
 */
export function restoreRemovalTargets(
  review: readonly OwnDeviceReview[],
  live: readonly DeviceSnapshot[] | null,
  choices: RestoreChoices,
): OwnDeviceReview[] {
  const removal = live === null ? null : new Map(live.map((device) => [deviceKey(device), device.removal]));
  return liveReviewRows(review, live).filter((device) =>
    (removal?.get(deviceKey(device)) ?? null) === null && reviewDeviceSelected(device, choices));
}

/**
 * The confirmed removals that still stand after the password step: only the exact device and
 * generation pairs already confirmed can remain, rechecked against fresh native facts and the
 * current account. Automatic choices whose flags cleared drop out; deliberate choices stay.
 */
export function recheckedRemovalTargets(
  confirmed: readonly OwnDeviceReview[],
  fresh: readonly OwnDeviceReview[],
  live: readonly DeviceSnapshot[] | null,
  choices: RestoreChoices,
): OwnDeviceReview[] {
  const confirmedKeys = new Set(confirmed.map(deviceKey));
  const freshRows = new Map(fresh.map((device) => [deviceKey(device), device]));
  return restoreRemovalTargets(fresh, live, choices).filter((device) => {
    const key = deviceKey(device);
    if (!confirmedKeys.has(key)) return false;
    const explicit = choices.get(key);
    if (explicit !== undefined) return explicit;
    const freshRow = freshRows.get(key);
    return freshRow !== undefined && (freshRow.unused || freshRow.unseenSinceRestore);
  });
}

/**
 * #59: whether "Get your backup from a trusted friend" opens by itself: on a device restored from
 * the recovery words, until the person dismissed or finished it, while no copy is found, installing
 * or installed.
 *
 * #65: only for an unresolved restore still in its foreground window (the backend ends it at its
 * deadline and once the restore settled), and only when the source chosen with the words, now
 * (`source`) or kept with the restore (`status.source`), permits it: none, or a friend.
 */
export function askOffersItself(available: boolean, dismissed: boolean, status: RestoreBackupSearch | null,
  source: RestoreSource | null = null): boolean {
  if (!available || dismissed || status === null || status.kind !== "searching") return false;
  const kept = status.source ?? null;
  if ((source !== null && source !== "friend") || (kept !== null && kept !== "friend")) return false;
  return status.foreground && !status.deviceName && !status.deviceSynced;
}

/** Whether a restore's search is open: an ask of a friend then installs at once, else it only reviews. */
export function searchOpen(status: RestoreBackupSearch): boolean {
  switch (status.kind) {
    case "searching":
    case "found":
    case "needs_unlock":
    case "confirm_install":
    case "asking":
      return true;
    default:
      return false;
  }
}

/** #59: the ask's phase to show: the search's own while it reads `asking`, else still connecting. */
export function askPhase(status: RestoreBackupSearch | null): RestoreAskPhase {
  return status?.kind === "asking" ? status.phase : "connecting";
}

/**
 * #59: the friend code the ask sends for what the field holds (a short code in its displayed form,
 * or a permanent code), or null for text that is no friend code.
 */
export function askCode(text: string): string | null {
  return friendCodeToLookUp(parseInviteInput(text));
}

/** #59: the one line Settings shows for the search, or null when there is nothing to say. */
export type SearchSummary = "searching" | "restoring" | "waiting" | "restored" | "not_found";

export function searchSummary(status: RestoreBackupSearch | null): SearchSummary | null {
  if (status === null) return null;
  switch (status.kind) {
    case "searching":
      return status.deviceSynced ? null : "searching";
    case "found":
    case "asking":
      return "restoring";
    case "needs_unlock":
      return status.action.kind === "fetch" ? "searching" : "waiting";
    case "confirm_install":
      return "waiting";
    case "installed":
      return status.key === null ? "restored" : "waiting";
    case "ended":
      return status.installed ? "restored" : "not_found";
    case "none":
      return "not_found";
    case "changed":
    case "failed":
      return "waiting";
  }
}

/** Owner request 2026-11-06: what a friend's copy would add here, the webview's own settings counted in. */
export interface MergeSummary {
  friends: readonly (string | null)[];
  spaces: readonly (string | null)[];
  settings: number;
}

/** What `review` adds once the webview's `unsetDocuments` are counted in, or null when it adds nothing. */
export function mergeSummary(review: BackupMergeReview, unsetDocuments: number): MergeSummary | null {
  const settings = review.settings + unsetDocuments;
  if (review.friends.length === 0 && review.spaces.length === 0 && settings === 0) return null;
  return { friends: review.friends, spaces: review.spaces, settings };
}

/** One line of a merge's list: the count, then up to `shown` names and how many more ("5 - Ada, Can +3" with a middle dot). */
export function mergeNames(names: readonly (string | null)[], shown = 3): string {
  const named = names.map((name) => name?.trim() ?? "").filter((name) => name !== "");
  if (named.length === 0) return String(names.length);
  const head = named.slice(0, shown);
  const more = names.length - head.length;
  return `${names.length} \u00b7 ${head.join(", ")}${more > 0 ? ` +${more}` : ""}`;
}
