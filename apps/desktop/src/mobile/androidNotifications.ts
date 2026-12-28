import { newestArrivals } from "../app/notifications/newestArrival";
import { inboxPreferencesStore } from "../app/notifications/inboxPreferences";
import { groupDataSnapshot, subscribeGroupData } from "../features/groups/groupData";
import { requestAndroidNative } from "../shared/platform/androidNative";
import { canonicalStore } from "../state/canonical/canonicalStore";
import {
  notificationPreferencesStore,
  soundsAudible,
} from "../app/notifications/notificationPreferences";
import {
  encodeNoticeTarget,
  parseNoticeTarget,
  type NoticeTarget,
} from "../app/notifications/noticeTarget";
import type { Notice } from "../app/notifications/notificationText";
import type { OsNotifier } from "../app/notifications/osNotifier";
import type { NoticeTargetOutcome } from "../app/notifications/openNoticeTarget";
import { scopedSpaceQueryStore } from "../features/scopedSpaces/scopedSpaceQueryStore";
import { notificationLevelsStore } from "../app/notifications/notificationLevels";
import { isAndroidRuntime } from "../shared/platform/mobileRuntime";
import { pushBackgroundPolicy, type BackgroundCopy } from "./backgroundNotifyPolicy";
import { SCOPED_SPACE_LIST_KEY } from "../features/scopedSpaces/scopedSpaceQueryRuntime";

export interface AndroidNotificationStatus {
  permissionGranted: boolean;
  enabled: boolean;
  audibleChannelEnabled: boolean;
  silentChannelEnabled: boolean;
  canRequest: boolean;
  /** Android 14+: false while full-screen call notices are not allowed. */
  fullScreenIntentAllowed?: boolean;
}
interface NativeCopy {
  genericTitle: string;
  genericBody: string;
  hiddenBody: string;
  channelName: string;
  silentChannelName: string;
  callChannelName: string;
  /** The wording Rust fills while the webview is paused (#3). */
  background: BackgroundCopy;
}
export interface BackgroundConnectionStatus {
  enabled: boolean;
  running: boolean;
  batteryOptimized: boolean;
}
interface Session {
  accountId: string;
  id: string;
  locked(): boolean;
  copy(): NativeCopy;
  open(target: NoticeTarget): NoticeTargetOutcome;
  ready: Promise<unknown>;
  stopped: boolean;
  pending: NoticeTarget[];
  draining: boolean;
  drainAgain: boolean;
}
let current: Session | null = null;
let status: AndroidNotificationStatus | null = null;
const listeners = new Set<() => void>();
export const nativeNotificationStatus = () => status;
export function followNativeNotificationStatus(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
function acceptStatus(value: unknown): AndroidNotificationStatus {
  if (
    typeof value !== "object" ||
    value === null ||
    ![
      "permissionGranted",
      "enabled",
      "audibleChannelEnabled",
      "silentChannelEnabled",
      "canRequest",
    ].every((key) => typeof (value as Record<string, unknown>)[key] === "boolean") ||
    ((value as Record<string, unknown>).fullScreenIntentAllowed !== undefined &&
      typeof (value as Record<string, unknown>).fullScreenIntentAllowed !== "boolean")
  )
    throw new Error("notification_native_failed");
  status = value as AndroidNotificationStatus;
  for (const listener of listeners) listener();
  return status;
}
export async function refreshNativeNotificationStatus() {
  return acceptStatus(await requestAndroidNative("notifications.status"));
}
export async function requestNativeNotificationPermission() {
  return acceptStatus(await requestAndroidNative("notifications.permission"));
}
export async function openNativeNotificationSettings() {
  await requestAndroidNative("notifications.settings");
}
/** Android 14+: opens this app's full-screen notification permission page. */
export async function openFullScreenIntentSettings() {
  await requestAndroidNative("notifications.fullScreenSettings");
}
/** Whether Android is on 14+ and calls may not show on the locked screen yet. */
export function fullScreenIntentMissing(status: AndroidNotificationStatus | null | undefined): boolean {
  return status?.fullScreenIntentAllowed === false;
}
function acceptBackground(value: unknown): BackgroundConnectionStatus {
  if (
    typeof value !== "object" ||
    value === null ||
    !["enabled", "running", "batteryOptimized"].every(
      (key) => typeof (value as Record<string, unknown>)[key] === "boolean",
    )
  )
    throw new Error("notification_native_failed");
  return value as BackgroundConnectionStatus;
}
/** The background connection (#3): whether it is on, runs, and Android still optimizes the app's battery. */
export async function backgroundConnectionStatus() {
  return acceptBackground(await requestAndroidNative("background.status"));
}
export async function setBackgroundConnection(enabled: boolean) {
  return acceptBackground(await requestAndroidNative("background.set", { enabled }));
}
export async function openBatteryOptimizationSettings() {
  await requestAndroidNative("background.batterySettings");
}
function active(session: Session) {
  const load = canonicalStore.getState().loadState;
  return (
    !session.stopped &&
    current === session &&
    load.kind === "ready" &&
    load.snapshot.account.state === "ready" &&
    load.snapshot.account.accountId === session.accountId
  );
}
function ownsSession(session: Session) {
  return !session.stopped && current === session;
}
function targetReady(session: Session, target: NoticeTarget): boolean {
  if (!active(session) || session.locked()) return false;
  if (target.kind !== "channel") return true;
  const groups = groupDataSnapshot();
  if (
    groups.accountId === session.accountId &&
    groups.groups.some(
      (group) =>
        group.groupId === target.spaceId &&
        group.textChannelId === target.channelId &&
        !group.archived &&
        !group.syncing,
    )
  )
    return true;
  const query = scopedSpaceQueryStore.getState();
  const list = query.entries[SCOPED_SPACE_LIST_KEY];
  // Space travel requires the actual account's Space list. Channel-specific data is
  // fetched by the route owner after travel; do not wait for an unmounted route to load it.
  return (
    query.accountId === session.accountId &&
    list?.kind === "spaceList" &&
    (list.status === "ready" || list.status === "refreshing")
  );
}
/**
 * A tap on the content-free push hint (m12): once the mailbox fetch settles, open the newest
 * conversation it brought; nothing new, and the app stays where it was.
 */
function openNewestArrival(session: Session) {
  void newestArrivals.settled().then((target) => {
    if (target === null || !ownsSession(session)) return;
    if (!session.pending.some((held) => encodeNoticeTarget(held) === encodeNoticeTarget(target)))
      session.pending.push(target);
    void drain(session);
  });
}
async function drain(session: Session) {
  if (session.draining) {
    session.drainAgain = true;
    return;
  }
  session.draining = true;
  try {
    await session.ready;
    if (!active(session)) return;
    if (session.locked()) return;
    const clicks = await requestAndroidNative<unknown>("notifications.takeClicks");
    // A temporarily unknown/loading canonical snapshot must not lose a native
    // receipt already consumed by takeClicks. Fresh readiness still gates opening.
    if (!ownsSession(session) || !Array.isArray(clicks)) return;
    for (const click of clicks) {
      if (typeof click !== "object" || click === null || click.accountId !== session.accountId)
        continue;
      if (click.newest === true) {
        openNewestArrival(session);
        continue;
      }
      const target = parseNoticeTarget(click.target);
      if (
        target !== null &&
        !session.pending.some((held) => encodeNoticeTarget(held) === encodeNoticeTarget(target))
      )
        session.pending.push(target);
    }
    session.pending = session.pending.slice(-8);
    const held: NoticeTarget[] = [];
    for (const target of session.pending) {
      if (!targetReady(session, target) || session.open(target) === "held") held.push(target);
    }
    session.pending = held;
  } catch {
    /* Unsupported/revoked native context never navigates. Keep bounded pending targets. */
  } finally {
    session.draining = false;
    if (session.drainAgain && !session.stopped) {
      session.drainAgain = false;
      void drain(session);
    }
  }
}
export function syncAndroidNotifications() {
  const session = current;
  if (!session || !active(session)) return;
  const prefs = notificationPreferencesStore.getState().preferences;
  const { background, ...copy } = session.copy();
  session.ready = requestAndroidNative("notifications.context", {
    accountId: session.accountId,
    sessionId: session.id,
    enabled: prefs.desktop,
    sounds: soundsAudible(prefs),
    showContent: prefs.showContent,
    doNotDisturb: prefs.doNotDisturb,
    locked: session.locked(),
    ...copy,
  })
    .then(acceptStatus)
    .catch(() => undefined);
  // Both mobile platforms publish account-private wake interests through Rust.
  pushBackgroundPolicy(session.accountId, background);
  void drain(session);
}
export function startAndroidNotifications(
  accountId: string,
  locked: () => boolean,
  copy: () => NativeCopy,
  open: (target: NoticeTarget) => NoticeTargetOutcome,
): () => void {
  const session: Session = {
    accountId,
    id: crypto.randomUUID(),
    locked,
    copy,
    open,
    ready: Promise.resolve(),
    stopped: false,
    pending: [],
    draining: false,
    drainAgain: false,
  };
  current = session;
  const changed = () => syncAndroidNotifications();
  const clicked = () => void drain(session);
  // Leaving the screen is the last moment the webview runs: Rust gets the newest rules then.
  const resumed = () => {
    if (document.visibilityState === "visible") {
      changed();
      void refreshNativeNotificationStatus().catch(() => undefined);
    } else changed();
  };
  const unsubscribe = notificationPreferencesStore.subscribe(changed);
  const stopCategories = inboxPreferencesStore.subscribe(changed);
  const stopLevels = notificationLevelsStore.subscribe(changed);
  if (isAndroidRuntime())
    void requestAndroidNative("background.session", { active: true }).catch(() => undefined);
  let policyQueued = false;
  const readinessChanged = () => {
    if (session.pending.some((target) => targetReady(session, target))) void drain(session);
    if (policyQueued) return;
    policyQueued = true;
    queueMicrotask(() => {
      policyQueued = false;
      if (active(session)) pushBackgroundPolicy(session.accountId, session.copy().background);
    });
  };
  const stopCanonical = canonicalStore.subscribe(readinessChanged);
  const stopQueries = scopedSpaceQueryStore.subscribe(readinessChanged);
  const stopGroups = subscribeGroupData(readinessChanged);
  window.addEventListener("hub:notification-click", clicked);
  window.addEventListener("focus", resumed);
  document.addEventListener("visibilitychange", resumed);
  changed();
  return () => {
    session.stopped = true;
    session.pending = [];
    session.drainAgain = false;
    unsubscribe();
    stopCategories();
    stopLevels();
    stopCanonical();
    stopQueries();
    stopGroups();
    window.removeEventListener("hub:notification-click", clicked);
    window.removeEventListener("focus", resumed);
    document.removeEventListener("visibilitychange", resumed);
    if (current === session) {
      current = null;
      const load = canonicalStore.getState().loadState;
      const account = load.kind === "ready" ? load.snapshot.account : null;
      const resetQueued =
        account?.state === "uninitialized" ||
        (account?.state === "ready" && account.accountId !== session.accountId) ||
        (account?.state === "recovery_required" &&
          account.accountId !== null &&
          account.accountId !== session.accountId);
      // A locked/rotated owner can remount for the same account. Clear only a
      // known reset/departure; unknown bootstrap state keeps the private held tap.
      void requestAndroidNative("notifications.context", {
        accountId: null,
        sessionId: "",
        enabled: false,
        locked: true,
        resetQueued,
      }).catch(() => undefined);
      // A locked or remounted owner keeps the background connection; a departed account ends it.
      if (resetQueued) {
        if (isAndroidRuntime())
          void requestAndroidNative("background.session", { active: false }).catch(() => undefined);
        pushBackgroundPolicy(null, session.copy().background);
      }
    }
  };
}
export function createAndroidOsNotifier(): OsNotifier {
  return {
    show(notice: Notice) {
      const session = current;
      if (!session || !active(session)) return;
      void session.ready
        .then(async () => {
          if (!active(session)) return;
          const prefs = notificationPreferencesStore.getState().preferences;
          if (!prefs.desktop || prefs.doNotDisturb) return;
          // On screen the app plays its own sound (#10): the system one stays quiet.
          await requestAndroidNative("notifications.show", {
            accountId: session.accountId,
            sessionId: session.id,
            title: notice.title,
            body: notice.body,
            target: notice.target ? encodeNoticeTarget(notice.target) : null,
            quiet: document.visibilityState === "visible",
          });
        })
        .catch(() => undefined);
    },
  };
}
