// Owns the recovery backup search, the exact copy decision, and the optional device review.
// A friend asked from Settings outside recovery still uses the fill-only merge review.

import { useEffect, useRef, useState } from "react";
import { useStore } from "zustand";

import { publishInboxEvent } from "../../app/notifications/inboxPublisher";
import { inboxStore, resolveInbox } from "../../app/notifications/inboxStore";
import {
  askFriendForRestoreBackup, confirmRestoreBackup, decideRestoreAnsweredFriends, declineFriendBackup, mergeFriendBackup, noteRestoreAttempt, removeDevices,
  restoreAnsweredFriends, restoreBackupAvailable, restoreBackupSearch, restoreDeviceReview, skipRestoreBackupSearch, type BackupMergeResult,
  type BackupMergeReview, type ContactSnapshot, type DeviceSnapshot, type OwnDeviceReview, type RestoreAnsweredFriend,
  type RestoreBackupAction, type RestoreBackupSearch, type RestoreCopyKey,
} from "../../bridge/backend";
import { commandErrorCode } from "../../bridge/commandErrors";
import { useRootPassword } from "../lock/useRootPassword";
import { listenForInvalidations } from "../../bridge/stateEvents";
import { formatDateTime } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { lastSeenAgo } from "../../shared/presence/personPresence";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubStatusDialog } from "../../shared/ui/overlay/HubStatusDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCheckbox } from "../../shared/ui/primitive/HubCheckbox";
import { canonicalStore, useCanonicalStore } from "../../state/canonical/canonicalStore";
import { refreshBackupBuddies } from "../backup/backupBuddyStore";
import { DeviceRemovalCue } from "../devices/DeviceRemovalCue";
import { deviceDisplayName } from "../devices/deviceModel";
import { completeBackupMerge, completeRestoreBackupInstall, unsetPreferenceDocuments, type ImportedHistory } from "../settings/accountStateExport";

import { AskFriendDialog, type AskResult, type AskTarget } from "./AskFriendDialog";
import { BackupMergeFacts } from "./BackupMergeFacts";
import {
  closeRestoreAsk, dismissRestoreAsk, openRestoreAsk, restoreAskDismissed, restoreAskStore,
} from "./restoreAskStore";
import { startedEmptyRemembered, takeRecoverySource, type RecoverySource } from "../recovery/recoverySource";
import {
  askOffersItself, coalescedReads, liveReviewRows, mergeSummary, pendingRestoreCopy, recheckedRemovalTargets,
  rememberRestoreDisposition, restoreCopyIdentity, restoreDecisionView, restoreDisposition, restorePollMs, restoreReadGuard, restoreStepHolds, restoreReviewDevices, restoreRemovalTargets, searchOpen,
  unusedReviewRows, withReviewChoice, type MergeSummary, type RestoreChoices, type RestorePhase,
} from "./restoreModel";
import { accountSessionStorage } from "../../shared/storage/scopedStorage";
import type { ToastId } from "../../shared/ui/overlay/toast";

/** #66: the account's live device list, or null while the snapshot is not this account's. */
function liveDevicesOf(accountId: string): readonly DeviceSnapshot[] | null {
  const state = canonicalStore.getState();
  return state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
    && state.loadState.snapshot.account.accountId === accountId
    ? state.loadState.snapshot.account.devices.items
    : null;
}

const NO_CONTACTS: readonly ContactSnapshot[] = [];
const NO_DEVICES: readonly DeviceSnapshot[] = [];

// Keep the direct ask open through review and cleanup, including owner remounts.
const friendRequests = new Map<string, { cancelled: boolean }>();
const offersToDecline = new Map<string, string>();

async function declineOffer(accountId: string, offerId: string) {
  try {
    await declineFriendBackup(offerId);
  } catch (error) {
    if (commandErrorCode(error) !== "account_import_selection_changed") throw error;
  }
  offersToDecline.delete(accountId);
}
type UnlockAction = Extract<RestoreBackupAction, { kind: "install" | "fetch" }>;

/** The installed copy's omissions, kept across the reload that applies its settings. */
const OMISSIONS_KEY = "hub.restore.omissions.v1";
/** The account whose device review the person finished. */
const REVIEWED_KEY = "hub.restore.devicesReviewed.v1";

function readSession(key: string): string | null {
  try {
    return accountSessionStorage.getItem(key);
  } catch {
    return null;
  }
}

function writeSession(key: string, value: string) {
  try {
    accountSessionStorage.setItem(key, value);
  } catch {
    // Without storage the step may show once more after a reload; nothing is lost.
  }
}

interface RestoreOmissions {
  skipped: boolean;
  left: boolean;
}

export function RestoreOwner({ accountId }: { accountId: string }) {
  const password = useRootPassword(accountId);
  return (
    <>
      <RestoreOwnerBody key={accountId} accountId={accountId} requestPassword={password.request} />
      {password.prompt}
    </>
  );
}

function RestoreOwnerBody({
  accountId,
  requestPassword,
}: {
  accountId: string;
  requestPassword(): Promise<string | null>;
}) {
  const { messages } = useI18n();
  const confirm = useConfirm();
  const [phase, setPhase] = useState<RestorePhase>("idle");
  const [status, setLocalStatus] = useState<RestoreBackupSearch | null>(null);
  const currentStatus = useRef(status);
  const setStatus = (next: RestoreBackupSearch) => {
    currentStatus.current = next;
    setLocalStatus(next);
    restoreAskStore.setState({ status: next });
  };
  const alive = useRef(true);
  const current = () => alive.current && liveDevicesOf(accountId) !== null;
  const [reads] = useState(() => restoreReadGuard(current));
  const working = useRef(false);
  const [busy, setBusy] = useState(false);
  const askOpen = useStore(restoreAskStore, (state) => state.open);
  const available = useStore(restoreAskStore, (state) => state.available);
  const [asking, setAsking] = useState(false);
  const askRequest = useRef<{ cancelled: boolean } | null>(null);
  const rejectedTokens = useRef(new Set<string>());
  const [reviewNeedsRetry, setReviewNeedsRetry] = useState(false);
  const [dismissedFetch, setDismissedFetch] = useState<string | null>(null);
  const contacts = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.contacts
      : NO_CONTACTS,
  );
  const [devices, setDevices] = useState<OwnDeviceReview[] | null>(null);
  // #179: the person chose Start empty; a later found copy is a bell item, never a blocking step.
  const [startedEmpty, setStartedEmpty] = useState(false);
  const startedEmptyRef = useRef(false);
  const decisions = useRef(new Map<string, "deferred" | "finished">());
  const [partial, setPartial] = useState<{ identity: string; history: ImportedHistory } | null>(null);
  const disposition = (key: RestoreCopyKey) => decisions.current.get(restoreCopyIdentity(key)) ?? restoreDisposition(key);
  // RT-2: the holders that answered as friends, and whether the person said "Not now" to them.
  const [answered, setAnswered] = useState<RestoreAnsweredFriend[]>([]);
  const [answeredDeferred, setAnsweredDeferred] = useState(false);
  const phaseRef = useRef(phase);
  phaseRef.current = phase;

  // #59: Settings reads the search and whether the ask may show from here.
  useEffect(() => {
    alive.current = true;
    restoreAskStore.setState({ accountId, available: false, status: null, open: false });
    restoreBackupAvailable().then((next) => {
      if (current()) restoreAskStore.setState({ available: next });
    }, () => undefined);
    return () => {
      if (askRequest.current !== null) askRequest.current.cancelled = true;
      alive.current = false;
      reads.supersede();
    };
  }, [accountId]);

  const rejectedKey = (token: string) => `hub.restore.rejected-review.v1.${accountId}.${token}`;
  const reviewRejected = (token: string) => rejectedTokens.current.has(token) || readSession(rejectedKey(token)) === "1";

  const acceptStatus = useRef<(next: RestoreBackupSearch) => void>(() => undefined);
  acceptStatus.current = (next) => {
    if (!current()) return;
    const key = pendingRestoreCopy(next);
    if (key !== null && key.owner !== accountId) return;
    if ((next.kind === "confirm_install" || next.kind === "needs_unlock") && next.action.kind === "install") {
      if (reviewRejected(next.action.token)) {
        setReviewNeedsRetry(true);
        next = { kind: "changed" };
      } else {
        setReviewNeedsRetry(false);
      }
    } else if (next.kind === "installed" || next.kind === "ended" || next.kind === "none") {
      setReviewNeedsRetry(false);
    }
    setStatus(next);
    if (next.kind === "needs_unlock" && next.action.kind === "fetch") return;
    const holds = restoreStepHolds(next, key !== null && disposition(key) !== null);
    if (phaseRef.current === "idle" && !startedEmptyRef.current && holds) setRestorePhase("backup");
    if (phaseRef.current === "backup" && !holds && next.kind !== "asking") {
      closeAsk();
      if (next.kind === "changed" || next.kind === "failed") setRestorePhase("done");
      else void toDevices(key === null);
    }
  };

  function setRestorePhase(next: RestorePhase) {
    phaseRef.current = next;
    setPhase(next);
  }

  function acceptActionStatus(next: RestoreBackupSearch) {
    reads.supersede();
    acceptStatus.current(next);
  }

  // The newest effect's read; `readStatus` runs it one at a time across effect restarts.
  const latestRead = useRef<() => Promise<void>>(async () => undefined);
  const [readStatus] = useState(() => coalescedReads(() => latestRead.current()));
  useEffect(() => {
    let listening = true;
    latestRead.current = async () => {
      if (!listening || working.current) return;
      const latest = reads.read();
      let next: RestoreBackupSearch;
      try {
        next = await restoreBackupSearch();
      } catch {
        return;
      }
      if (!listening || !latest()) return;
      acceptStatus.current(next);
      try {
        const friends = await restoreAnsweredFriends();
        if (listening && latest()) setAnswered(friends);
      } catch {
        // Read again at the next account change.
      }
    };
    void readStatus();
    let unlisten: (() => void) | null = null;
    void listenForInvalidations((event) => {
      if (event.accountId !== null && event.accountId !== accountId) return;
      if (event.full || event.scopes.some((scope) => scope.kind === "account")) {
        reads.supersede();
        void readStatus();
      }
    }).then((stop) => {
      if (!listening) { stop(); return; }
      unlisten = stop;
      // A change between the first read and the subscription.
      void readStatus();
    }, () => undefined);
    return () => { listening = false; reads.supersede(); unlisten?.(); };
  }, [accountId, readStatus]);
  const pollMs = restorePollMs(phase, status, asking);
  useEffect(() => {
    if (pollMs === null) return;
    const timer = window.setInterval(() => void readStatus(), pollMs);
    return () => window.clearInterval(timer);
  }, [pollMs, readStatus]);

  const pending = pendingRestoreCopy(status);
  const pendingIdentity = pending === null ? null : restoreCopyIdentity(pending);
  const decision = pending === null ? null : disposition(pending);
  const inboxKey = pendingIdentity !== null && decision === null ? `backup-found:${pendingIdentity}` : null;
  const inboxReady = useStore(inboxStore, (state) => state.accountId === accountId && state.ready);
  const holder = status?.kind === "confirm_install" ? status.holderName ?? "" : "";
  const settledStatus = status?.kind === "none" || status?.kind === "ended" || status?.kind === "installed";
  useEffect(() => {
    if (!inboxReady || (pendingIdentity === null && !settledStatus)) return;
    const reconcile = () => {
      const inbox = inboxStore.getState();
      if (!current() || inbox.accountId !== accountId) return;
      const settled = new Set(inbox.document.items.flatMap((item) =>
        item.kind === "backupFound" && item.source.type === "status" && item.outcome === null && item.source.key !== inboxKey
          ? [item.source.key] : []));
      if (settled.size > 0) resolveInbox({ resolvedStatuses: settled });
    };
    reconcile();
    // The publisher can insert a queued event after the user has already made a decision.
    const stop = inboxStore.subscribe((next, previous) => {
      if (next.document.items !== previous.document.items) reconcile();
    });
    if (inboxKey !== null) publishInboxEvent(accountId, {
      id: inboxKey, kind: "backupFound", at: Date.now(), actor: "", context: holder,
      source: { type: "status", key: inboxKey, route: "/settings/privacy?tab=security" }, ext: {},
    });
    return stop;
  }, [accountId, inboxKey, inboxReady, holder, pendingIdentity, settledStatus]);

  // What the installed copy could not bring back yet: settings that did not apply, and signed
  // records that wait for a friend or device to sync them. Before a reload, it waits in
  // the account's session storage and shows once after it.
  function showRestoreOmissions(omissions: RestoreOmissions) {
    if (omissions.skipped) {
      toast.show({ tone: "warning", title: messages.settings.accountBackupSettingsSkipped, dedupeKey: "restore-settings-skipped" });
    }
    if (omissions.left) {
      toast.show({ tone: "info", title: messages.settings.accountBackupImportLeft, dedupeKey: "restore-records-left" });
    }
  }
  function announceRestoreOmissions(installed: Extract<RestoreBackupSearch, { kind: "installed" }>, reloads: boolean) {
    const omissions = { skipped: installed.settingsSkipped.length > 0, left: installed.recordsLeft > 0 };
    if (!omissions.skipped && !omissions.left) return;
    if (!reloads) { showRestoreOmissions(omissions); return; }
    try {
      accountSessionStorage.setItem(OMISSIONS_KEY, JSON.stringify(omissions));
    } catch {
      showRestoreOmissions(omissions);
    }
  }
  const showOmissions = useRef(showRestoreOmissions);
  showOmissions.current = showRestoreOmissions;
  useEffect(() => {
    let saved: string | null = null;
    try {
      saved = accountSessionStorage.getItem(OMISSIONS_KEY);
      accountSessionStorage.removeItem(OMISSIONS_KEY);
    } catch {
      return;
    }
    if (saved === null) return;
    try {
      const omissions = JSON.parse(saved) as Partial<RestoreOmissions>;
      showOmissions.current({ skipped: omissions.skipped === true, left: omissions.left === true });
    } catch {
      // An unreadable note shows nothing.
    }
  }, []);

  // #179: the source chosen with the recovery words. A device or a file suppresses the automatic
  // friend ask; a friend opens it as soon as the restored account may ask (the ask command needs a
  // ready account), while no choice keeps the old automatic offer. Start empty also survives a
  // reload for this window session, so a copy found later stays a bell item, never a blocking step.
  const chosenSource = useRef<RecoverySource | null | undefined>(undefined);
  const sourceReadFor = useRef<string | null>(null);
  useEffect(() => {
    if (sourceReadFor.current === accountId) return;
    sourceReadFor.current = accountId;
    chosenSource.current = takeRecoverySource(accountId);
    startedEmptyRef.current = chosenSource.current === "empty" || startedEmptyRemembered(accountId);
    setStartedEmpty(startedEmptyRef.current);
  }, [accountId]);

  // #65: the chosen source is kept with this device's restore once its search is open, so a later
  // start knows it too (the in-memory choice is consumed above).
  const sourceNoted = useRef(false);
  useEffect(() => {
    const source = chosenSource.current;
    if (sourceNoted.current || source === undefined || source === null || status?.kind !== "searching") return;
    if (status.source === source) { sourceNoted.current = true; return; }
    sourceNoted.current = true;
    noteRestoreAttempt(source, false).then((saved) => { if (!saved) sourceNoted.current = false; },
      () => { sourceNoted.current = false; });
  }, [status]);

  // #59: the ask offers itself once a first read shows no copy found or on its way.
  const offered = useRef(false);
  useEffect(() => {
    if (offered.current || chosenSource.current === undefined) return;
    if (chosenSource.current === "device" || chosenSource.current === "file" || chosenSource.current === "empty") {
      offered.current = true;
      return;
    }
    if (!askOffersItself(available, restoreAskDismissed(accountId), status, chosenSource.current)) return;
    offered.current = true;
    openRestoreAsk();
  }, [accountId, available, status]);

  async function rootPasswordForAction(): Promise<string | undefined | null> {
    const secret = await requestPassword();
    return secret === null ? null : secret === "" ? undefined : secret;
  }

  const askBlocksRestore = () => friendRequests.get(accountId)?.cancelled === false;

  async function runRestoreAction<T>(action: () => Promise<T>): Promise<T | null> {
    if (working.current || !current() || askBlocksRestore()) return null;
    working.current = true;
    reads.supersede();
    setBusy(true);
    try {
      return await action();
    } catch (error) {
      if (current()) toast.show({ tone: "danger", title: messages.settings.accountBackupImportFailed(commandErrorCode(error)), dedupeKey: "restore-confirm" });
      return null;
    } finally {
      working.current = false;
      if (current()) {
        setBusy(false);
        void readStatus();
      }
    }
  }

  function remember(key: RestoreCopyKey, result: "deferred" | "finished") {
    const identity = restoreCopyIdentity(key);
    decisions.current.set(identity, result);
    rememberRestoreDisposition(key, result);
    if (inboxStore.getState().accountId === accountId) {
      resolveInbox({ resolvedStatuses: new Set([`backup-found:${identity}`]) });
    }
  }

  async function finishInstall(installed: Extract<RestoreBackupSearch, { kind: "installed" }>, secret?: string) {
    const { key } = installed;
    if (key === null) return;
    const identity = restoreCopyIdentity(key);
    const stillSelected = () => {
      const shown = currentStatus.current;
      return current() && shown?.kind === "installed" && shown.key !== null && restoreCopyIdentity(shown.key) === identity;
    };
    if (!stillSelected()) return;
    let result;
    try {
      result = await completeRestoreBackupInstall(accountId, installed, secret, stillSelected);
    } catch (error) {
      if (secret !== undefined || commandErrorCode(error) !== "app_password_current_required" || !stillSelected()) throw error;
      const password = await rootPasswordForAction();
      if (password === null || !stillSelected()) return;
      result = await completeRestoreBackupInstall(accountId, installed, password, stillSelected);
    }
    if (!stillSelected() || result.kind === "cancelled") return;
    if (result.kind === "incomplete") {
      setPartial({ identity, history: result.history });
      return;
    }
    remember(key, "finished");
    setPartial(null);
    closeAsk();
    void refreshBackupBuddies().catch(() => undefined);
    if (phaseRef.current !== "backup") void noteRestoreAttempt(null, true).catch(() => undefined);
    acceptActionStatus({ ...result.delivery, key: null, ciphertextHash: null, preferences: null, history: null });
    announceRestoreOmissions(result.delivery, result.reload);
    toast.show({ tone: "positive", title: messages.devices.restore.installedDetail(installed.contacts,
      installed.spaces, installed.contactsWaiting, installed.contactsFailed), dedupeKey: "restore-installed" });
    if (result.reload) window.location.reload();
  }

  function runUnlock(action: UnlockAction) {
    const matches = () => {
      const shown = currentStatus.current;
      if (!current() || (shown?.kind !== "confirm_install" && shown?.kind !== "needs_unlock")) return false;
      const next = shown.action;
      return action.kind === "fetch"
        ? next.kind === "fetch" && next.target === action.target
        : !reviewRejected(action.token) && next.kind === "install" && next.token === action.token &&
          restoreCopyIdentity(next.key) === restoreCopyIdentity(action.key);
    };
    return runRestoreAction(async () => {
      if (!matches()) return null;
      const password = await rootPasswordForAction();
      if (password === null || !matches()) return null;
      const next = await confirmRestoreBackup(action, password);
      if (!current()) return null;
      if (action.kind === "install" && next.kind === "changed") {
        rejectedTokens.current.add(action.token);
        writeSession(rejectedKey(action.token), "1");
        setReviewNeedsRetry(true);
        setRestorePhase("done");
      }
      acceptActionStatus(next);
      if (next.kind === "changed" || next.kind === "failed" || next.kind === "ended" || next.kind === "none") closeAsk();
      if (action.kind === "install" && next.kind === "installed") await finishInstall(next, password);
      return next;
    });
  }

  const fetchAction = status?.kind === "needs_unlock" && status.action.kind === "fetch" ? status.action : null;
  const showFetch = fetchAction !== null && (askOpen ||
    (!startedEmpty && phase !== "done" && dismissedFetch !== fetchAction.target));
  const retryFetchTarget = fetchAction !== null && !showFetch && !startedEmpty ? fetchAction.target : null;
  const retry = useRef<(target: string | null) => void>(() => {});
  retry.current = (target) => {
    if (target !== null) {
      void runUnlock({ kind: "fetch", target });
      return;
    }
    void runRestoreAction(async () => {
      acceptActionStatus(await confirmRestoreBackup({ kind: "retry" }));
    });
  };
  const searchFailure = retryFetchTarget !== null ? "fetch" : reviewNeedsRetry ? "changed"
    : status?.kind === "changed" || status?.kind === "failed" ? status.kind : null;
  useEffect(() => {
    if (searchFailure === null) return;
    const text = messages.devices.restore;
    let active = true;
    const cue = toast.show({
      tone: "warning", title: searchFailure === "fetch" ? text.fetchUnlock
        : searchFailure === "changed" ? text.targetChanged : text.searchFailed,
      duration: "persistent", dedupeKey: "restore-search-retry",
      action: { label: messages.common.retry, onAction() { if (active) retry.current(retryFetchTarget); } },
    });
    return () => {
      active = false;
      toast.dismiss(cue);
    };
  }, [searchFailure, retryFetchTarget, messages]);

  async function askFriend(target: AskTarget): Promise<AskResult> {
    if (!current() || working.current || friendRequests.has(accountId)) return { busy: true };
    const request = { cancelled: false };
    const currentAsk = () => current() && !request.cancelled;
    friendRequests.set(accountId, request);
    askRequest.current = request;
    let offerToDecline: string | undefined;
    setAsking(true);
    try {
      const previousOffer = offersToDecline.get(accountId);
      if (previousOffer !== undefined) await declineOffer(accountId, previousOffer);
      if (!currentAsk()) return { errorCode: "account_import_selection_changed" };
      const password = await rootPasswordForAction();
      if (password === null || !currentAsk()) return { errorCode: "app_password_current_required" };
      const result = await askFriendForRestoreBackup(
        "code" in target ? { code: target.code } : { accountId: target.accountId },
        password,
      );
      offerToDecline = result.review?.offerId;
      if (!currentAsk()) return { errorCode: "account_import_selection_changed" };
      acceptActionStatus(result.status);
      if (result.outcome === "installed" && pendingRestoreCopy(result.status) === null) closeAsk();
      if (result.outcome === "review" && result.review !== null) {
        const summary = mergeSummary(result.review, unsetPreferenceDocuments(accountId, result.review.documents));
        if (summary === null) return { nothing: result.review };
        closeAsk();
        if (await confirmMerge(result.review, summary, currentAsk)) offerToDecline = undefined;
        return { outcome: "review" };
      }
      // Outside a restore no found copy waits for an unlock: the account key did not open here.
      if (result.outcome === "needs_unlock" && !searchOpen(result.status)) return { errorCode: "device_admin_unavailable" };
      return { outcome: result.outcome };
    } catch (error) {
      return { errorCode: commandErrorCode(error) };
    } finally {
      if (offerToDecline !== undefined) {
        offersToDecline.set(accountId, offerToDecline);
        if (current()) {
          try {
            await declineOffer(accountId, offerToDecline);
          } catch (error) {
            if (current()) toast.show({ tone: "danger", title: messages.devices.error(commandErrorCode(error)), dedupeKey: "restore-ask-decline" });
          }
        }
      }
      askRequest.current = null;
      friendRequests.delete(accountId);
      if (current()) {
        setAsking(false);
        void readStatus();
      }
    }
  }
  function closeAsk() {
    if (!current()) return;
    dismissRestoreAsk(accountId);
    closeRestoreAsk();
  }
  function dismissAsk() {
    if (askRequest.current !== null) askRequest.current.cancelled = true;
    closeAsk();
  }
  // Owner request 2026-11-06: the reviewed copy merges only once the person confirms.
  async function confirmMerge(review: BackupMergeReview, summary: MergeSummary, currentAsk: () => boolean): Promise<boolean> {
    const merge = messages.devices.restore.ask.merge;
    let nativeMerge: Promise<BackupMergeResult> | undefined;
    let merged = false;
    const answer = await confirm<BackupMergeResult>({
      title: merge.title,
      description: merge.description,
      details: <BackupMergeFacts review={review} summary={summary} />,
      confirmLabel: merge.confirm,
      action: async (signal) => {
        try {
          if (!currentAsk() || signal.aborted) return { ok: false, message: messages.devices.restore.targetChanged };
          nativeMerge = mergeFriendBackup(review.offerId);
          const result = await nativeMerge;
          merged = true;
          return { ok: true, value: result };
        } catch (error) {
          return { ok: false, message: messages.devices.error(commandErrorCode(error)) };
        }
      },
    });
    // Closing the confirmation host can resolve its queue before the native command returns.
    await nativeMerge?.catch(() => undefined);
    if (!currentAsk() || answer.status !== "confirmed" || answer.value === undefined) return merged;
    const result = answer.value;
    const filled = completeBackupMerge(accountId, result);
    toast.show({
      tone: "positive",
      title: merge.added(result.contacts + result.contactsWaiting, result.spaces, filled.settings),
      dedupeKey: "backup-merge",
      ...(filled.reload ? { action: { label: messages.settings.accountBackupImportRestart, onAction() { window.location.reload(); } } } : {}),
    });
    if (result.settingsSkipped.length > 0) {
      toast.show({ tone: "warning", title: messages.settings.accountBackupSettingsSkipped, dedupeKey: "backup-merge-skipped" });
    }
    return merged;
  }

  // #66: the "Remove unused devices" notice: its id, so it goes on Review, on the review's end, when
  // the live list no longer names one of its devices unused, on an account switch and on unmount.
  const reviewToast = useRef<ToastId | null>(null);
  const reviewRows = useRef<OwnDeviceReview[]>([]);
  function dismissReviewToast() {
    if (reviewToast.current !== null) toast.dismiss(reviewToast.current);
    reviewToast.current = null;
    reviewRows.current = [];
  }
  const dismissReview = useRef(dismissReviewToast);
  dismissReview.current = dismissReviewToast;
  useEffect(() => () => dismissReview.current(), [accountId]);
  // The restore step's live source: this account's devices, unused or unseen since the restore.
  const liveUnused = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      && state.loadState.snapshot.account.accountId === accountId
      ? restoreReviewDevices(state.loadState.snapshot.account.devices.items).map((device) => `${device.deviceId}:${device.deviceGeneration}`).join(",")
      : null);
  useEffect(() => {
    if (reviewToast.current === null) return;
    const live = liveDevicesOf(accountId);
    if (live !== null && unusedReviewRows(reviewRows.current, live).length === 0) dismissReview.current();
  }, [accountId, liveUnused]);

  async function toDevices(settle = true) {
    if (!current()) return;
    setRestorePhase("done");
    // #65: the person went on from the restore step: no prompt of this restore offers itself again.
    if (settle) void noteRestoreAttempt(null, true).catch(() => undefined);
    if (readSession(REVIEWED_KEY) === accountId) return;
    let others: OwnDeviceReview[];
    try {
      // Only devices the account still lets act: a removed one never comes back here.
      others = await restoreDeviceReview();
    } catch {
      return;
    }
    const live = current() ? liveDevicesOf(accountId) : null;
    if (live === null || unusedReviewRows(others, live).length === 0) return;
    const text = messages.devices.restore;
    dismissReviewToast();
    reviewRows.current = others;
    reviewToast.current = toast.show({
      tone: "info",
      title: text.reviewTitle,
      description: text.reviewLead,
      duration: "persistent",
      dedupeKey: "restore-device-review",
      action: {
        label: text.review,
        onAction() {
          if (!current()) return;
          dismissReview.current();
          // The list as it is now, not as it was when the notice appeared.
          void restoreDeviceReview().then((current) => {
            const live = liveDevicesOf(accountId);
            if (!alive.current || live === null) return;
            const rows = liveReviewRows(current, live);
            if (rows.length === 0) return;
            setDevices(rows);
            setRestorePhase("devices");
          }, () => undefined);
        },
      },
    });
  }
  function finishDevices() {
    if (!current()) return;
    writeSession(REVIEWED_KEY, accountId);
    dismissReviewToast();
    setRestorePhase("done");
  }

  if (phase === "devices" && devices !== null) return <DevicesStep accountId={accountId} devices={devices} onDone={finishDevices} />;
  const waitingForAsk = askBlocksRestore();
  const view = restoreDecisionView(status, decision === "finished" || (decision === "deferred" && !askOpen));
  if (pending !== null && (!startedEmpty || askOpen) && view !== null &&
    (status?.kind === "confirm_install" || status?.kind === "installed")) {
    return <RestoreDecisionDialog key={pendingIdentity} status={status} busy={busy} waitingForAsk={waitingForAsk}
      history={partial !== null && partial.identity === pendingIdentity ? partial.history : null}
      onDismiss={() => {
        if (working.current || !current() || currentStatus.current !== status) return;
        remember(pending, "deferred");
        if (askOpen && !waitingForAsk && status.kind === "confirm_install" && status.holderAccount !== null) {
          // The direct answer can be covering a different retained offer.
          // Defer only this token, without opening the root for installation.
          void runRestoreAction(async () => {
            const next = await confirmRestoreBackup({ ...status.action, kind: "defer" });
            if (!current()) return;
            acceptActionStatus(next);
            if (next.kind === "confirm_install" && restoreCopyIdentity(next.action.key) !== pendingIdentity) return;
            closeAsk();
            if (phaseRef.current === "backup") void toDevices(false);
          });
          return;
        }
        closeAsk();
        setStatus({ ...status });
        if (phase === "backup") void toDevices(false);
        void readStatus();
      }}
      onConfirm={() => {
        if (status.kind === "confirm_install") void runUnlock(status.action);
        else void runRestoreAction(() => finishInstall(status));
      }} />;
  }
  if (status?.kind === "needs_unlock" && (showFetch ||
    (pending !== null && (askOpen || (!startedEmpty && decision === null))))) {
    return <BackupStep status={status} busy={busy} waitingForAsk={waitingForAsk} dismissOnly onSkip={() => {
      if (working.current || !current() || currentStatus.current !== status) return;
      if (pending !== null) remember(pending, "deferred");
      if (status.action.kind === "fetch") setDismissedFetch(status.action.target);
      dismissAsk();
      setStatus({ ...status });
      if (phase === "backup") void toDevices(false);
      else setRestorePhase("done");
      void readStatus();
    }} onUnlock={() => void runUnlock(status.action)} />;
  }
  if (askOpen) {
    return <AskFriendDialog status={status} friends={contacts.filter((contact) => contact.state === "accepted")}
      onAsk={askFriend} onClose={dismissAsk} />;
  }
  if (!startedEmpty && phase === "backup" && status !== null &&
    (restoreStepHolds(status, decision !== null) || status.kind === "asking")) {
    return <BackupStep status={status} busy={busy} waitingForAsk={waitingForAsk} onAsk={available ? openRestoreAsk : undefined} onSkip={() => {
      void runRestoreAction(async () => {
        const text = messages.devices.restore;
        const answer = await confirm({ title: text.skipTitle, description: text.skipDescription,
          confirmLabel: text.continueWithoutBackup, tone: "danger" });
        if (answer.status !== "confirmed" || !current()) return;
        // A review or install that arrived during the confirmation owns the next decision.
        const latest = await restoreBackupSearch();
        if (!current()) return;
        acceptActionStatus(latest);
        if (latest.kind === "needs_unlock" || restoreDecisionView(latest, false) !== null ||
          !(restoreStepHolds(latest) || latest.kind === "asking")) return;
        // Leave only once Skip is saved. A failed save keeps this step.
        await skipRestoreBackupSearch();
        void toDevices();
      });
    }} />;
  }
  if (answered.length > 0 && !answeredDeferred && phase !== "backup" && phase !== "devices") {
    return <AnsweredFriends friends={answered} onNotNow={() => setAnsweredDeferred(true)} onSend={async (keep) => {
      const skip = answered.map((friend) => friend.accountId).filter((id) => !keep.includes(id));
      try {
        await decideRestoreAnsweredFriends(keep, skip);
        if (current()) {
          setAnswered([]);
          void readStatus();
        }
      } catch (error) {
        toast.show({ tone: "danger", title: messages.devices.error(commandErrorCode(error)), dedupeKey: "restore-answered" });
      }
    }} />;
  }
  return null;
}

function BackupStep({ status, busy, waitingForAsk, dismissOnly = false, onAsk, onSkip, onUnlock }: {
  status: RestoreBackupSearch;
  busy: boolean;
  waitingForAsk: boolean;
  dismissOnly?: boolean;
  /** #59: opens "Get your backup from a trusted friend"; absent when this device may not ask. */
  onAsk?: () => void;
  onSkip(): void;
  onUnlock?: () => void;
}) {
  const { messages } = useI18n();
  const text = messages.devices.restore;
  const device = status.kind === "searching" ? status.deviceName : null;
  const fetching = status.kind === "needs_unlock" && status.action.kind === "fetch";
  const dismissLocked = busy || (waitingForAsk && !dismissOnly);
  const footer = <>
      <HubButton variant="secondary" disabled={dismissLocked} onClick={onSkip}>{dismissOnly ? text.notNow : text.continueWithoutBackup}</HubButton>
      {!device && onAsk !== undefined && (status.kind === "searching" || status.kind === "asking") && (
        <HubButton variant="primary" disabled={busy || waitingForAsk} onClick={onAsk}>{text.askFriend}</HubButton>
      )}
      {status.kind === "needs_unlock" && (
        <HubButton variant="primary" state={busy ? "busy" : "idle"} disabled={busy || waitingForAsk} onClick={onUnlock}>
          {fetching ? text.unlockToFetch : text.restore}
        </HubButton>
      )}
    </>;
  return (
    <HubStatusDialog
      open
      onClose={onSkip}
      dismissLocked={dismissLocked}
      size="md"
      title={text.title}
      closeLabel={messages.common.close}
      step={status.kind === "found" ? text.found
        : status.kind === "needs_unlock" ? fetching ? text.fetchUnlock : text.needsUnlock
          : device ? text.connectingDevice(device) : text.searching}
      content={<>
        {waitingForAsk && <p role="status">{text.askPending}</p>}
        {status.kind === "needs_unlock" && status.action.kind === "install" && text.settingsOverwrite}
      </>}
      tip={!device && status.kind !== "needs_unlock" ? { label: messages.common.details, children: text.searchingDetail } : undefined}
      footer={footer}
    />
  );
}

export function DevicesStep({ accountId, devices: reviewed, onDone }: { accountId: string; devices: OwnDeviceReview[]; onDone(): void }) {
  const { messages, localeTag } = useI18n();
  const password = useRootPassword(accountId);
  const text = messages.devices.restore;
  const confirm = useConfirm();
  const liveDevices = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      && state.loadState.snapshot.account.accountId === accountId
      ? state.loadState.snapshot.account.devices.items
      : null);
  const projectionDevices = liveDevices ?? NO_DEVICES;
  const removalIn = (list: readonly DeviceSnapshot[], device: OwnDeviceReview) =>
    list.find((row) =>
      row.deviceId === device.deviceId && row.deviceGeneration === device.deviceGeneration)?.removal ?? null;
  const removalOf = (device: OwnDeviceReview) => removalIn(projectionDevices, device);
  // #66/#84: a device removed meanwhile (here, on the Devices page or by a sibling) leaves the
  // list; a failed removal stays for its retry. Fresh native evidence replaces stale rows.
  const [freshReview, setFreshReview] = useState<OwnDeviceReview[] | null>(null);
  const currentReviewed = freshReview ?? reviewed;
  const devices = liveReviewRows(currentReviewed, liveDevices);
  const [choices, setChoices] = useState<RestoreChoices>(() => new Map());
  const chosenDevices = restoreRemovalTargets(currentReviewed, liveDevices, choices);
  const chosen = new Set(chosenDevices.map((device) => device.deviceId));
  const [busy, setBusy] = useState(false);
  // #76/#84: names are numbered from the account's whole roster (including hidden removed
  // devices) exactly as the ledger, connection list and inspector number them.
  const namingRoster = liveDevices ?? devices.map((device) => ({ ...device, isLocal: false }));
  const now = Date.now();
  const seen = (atMs: number | null) => {
    if (atMs === null) return text.notSeen;
    const ago = lastSeenAgo(now, atMs);
    return text.lastSeen(ago === "now" ? new Intl.RelativeTimeFormat(localeTag, { numeric: "auto" }).format(0, "second")
      : new Intl.RelativeTimeFormat(localeTag, { numeric: "auto" }).format(-ago.value, ago.unit));
  };
  const failed = devices.filter((device) => removalOf(device) === "failed");
  const hasRemoval = devices.some((device) => removalOf(device) !== null);
  const chosenCount = chosenDevices.length;
  const resolved = devices.length === 0 && !busy;
  const done = useRef(onDone);
  done.current = onDone;
  useEffect(() => { if (resolved) done.current(); }, [resolved]);

  async function runRemoval(targets: OwnDeviceReview[], closeWhenDone: boolean, recheckAfterPassword = false) {
    if (targets.length === 0) return;
    setBusy(true);
    try {
      const secret = await password.request();
      if (secret === null) return;
      let confirmed = targets;
      if (recheckAfterPassword) {
        if (liveDevicesOf(accountId) === null) return;
        const fresh = await restoreDeviceReview();
        const live = liveDevicesOf(accountId);
        if (live === null) return;
        setFreshReview(fresh);
        confirmed = recheckedRemovalTargets(targets, fresh, live, choices);
        const dropped = targets.length - confirmed.length;
        if (dropped > 0) {
          toast.show({ tone: "warning", title: text.removeSkipped(dropped), dedupeKey: "restore-remove-skipped" });
        }
        if (confirmed.length === 0) return;
      }
      const result = await removeDevices(
        confirmed.map(({ deviceId, deviceGeneration }) => ({ deviceId, deviceGeneration })),
        secret === "" ? undefined : secret,
      );
      if (result.snapshot !== null) canonicalStore.getState().acceptSnapshot(result.snapshot);
      if (result.removed > 0) toast.show({ tone: "positive", title: text.removed(result.removed), dedupeKey: "restore-removed" });
      if (result.incomplete) toast.show({ tone: "warning", title: text.removeIncomplete, dedupeKey: "restore-remove-incomplete" });
      const after = result.snapshot !== null && result.snapshot.account.state === "ready"
        ? result.snapshot.account.devices.items
        : projectionDevices;
      // A removal still running (removing or publishing) stays on its row; only a finished one closes.
      if (closeWhenDone && !confirmed.some((device) => removalIn(after, device) !== null)) onDone();
    } catch (error) {
      toast.show({ tone: "danger", title: messages.devices.error(commandErrorCode(error)), dedupeKey: "restore-remove-failed" });
    } finally {
      setBusy(false);
    }
  }

  async function remove() {
    const picked = restoreRemovalTargets(currentReviewed, liveDevicesOf(accountId), choices);
    if (picked.length === 0) return;
    const answer = await confirm({ title: text.removeTitle(picked.length), description: text.removeDescription,
      confirmLabel: text.removeSelected(picked.length), tone: "danger" });
    if (answer.status !== "confirmed") return;
    const live = liveDevicesOf(accountId);
    if (live === null) return;
    const targets = recheckedRemovalTargets(picked, currentReviewed, live, choices);
    const dropped = picked.length - targets.length;
    if (dropped > 0) {
      toast.show({ tone: "warning", title: text.removeSkipped(dropped), dedupeKey: "restore-remove-skipped" });
    }
    if (targets.length === 0) return;
    await runRemoval(targets, true, true);
  }

  return (
    <>
    <HubDialog open onClose={onDone} size="md" title={text.reviewTitle} description={text.reviewLead} closeLabel={messages.common.close}
      contentProps={{ "data-mobile-page": "" }}
      footer={<>
        <HubButton variant="secondary" disabled={busy} onClick={onDone}>
          {hasRemoval ? text.reviewDone : text.keepAll}
        </HubButton>
        {failed.length > 0 && (
          <HubButton variant="danger" state={Boolean(busy) ? "busy" : "idle"} disabled={busy} onClick={() => void runRemoval(failed, false)}>
            {messages.devices.retryRemoval(failed.length)}
          </HubButton>
        )}
        {chosenCount > 0 && (
          <HubButton variant="danger" state={Boolean(busy) ? "busy" : "idle"} disabled={busy} onClick={() => void remove()}>
            {text.removeSelected(chosenCount)}
          </HubButton>
        )}
      </>}>
      <ul data-scope="restore-devices" data-part="list" className="hub-has-scope hub-scope-restore-devices hub-has-part hub-part-list">
        {devices.map((device) => {
          const name = deviceDisplayName({ ...device, isLocal: false }, namingRoster, messages.devices);
          const platform = device.platform === null ? null : (text.platform[device.platform] ?? device.platform);
          const removal = removalOf(device);
          return (
            <li key={device.deviceId} data-scope="restore-devices" data-part="row" data-unused={(device.unused || device.unseenSinceRestore) || undefined}
              data-removal={removal ?? undefined}
              className="hub-has-scope hub-scope-restore-devices hub-has-part hub-part-row">
              <HubCheckbox checked={chosen.has(device.deviceId)} disabled={busy || removal !== null}
                label={<span data-scope="restore-devices" data-part="text" className="hub-has-scope hub-scope-restore-devices hub-has-part hub-part-text">
                  <b dir="auto">{platform === null ? name : `${name} · ${platform}`}</b>
                  {removal === null
                    ? <span data-type="caption">{seen(device.lastSeenMs)}</span>
                    : <DeviceRemovalCue removal={removal} />}
                </span>}
                onCheckedChange={(checked) => setChoices((current) => withReviewChoice(current, device, checked))} />
            </li>
          );
        })}
      </ul>
    </HubDialog>
    {password.prompt}
    </>
  );
}

function RestoreDecisionDialog({ status, history, busy, waitingForAsk, onDismiss, onConfirm }: {
  status: Extract<RestoreBackupSearch, { kind: "confirm_install" | "installed" }>;
  history: ImportedHistory | null;
  busy: boolean;
  waitingForAsk: boolean;
  onDismiss(): void;
  onConfirm(): void;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.devices.restore;
  // #64: the holder by name, never by id; the copy's own date, else when it was found.
  const review = status.kind === "confirm_install" ? status : null;
  const holder = review?.holderName?.trim() || null;
  const made = review?.preview?.createdAtMs ?? null;
  const fact = (label: string, value: string) => (
    <div data-scope="restore-confirm" data-part="fact" className="hub-has-scope hub-scope-restore-confirm hub-has-part hub-part-fact">
      <dt data-type="caption">{label}</dt>
      <dd>{value}</dd>
    </div>
  );
  return (
    <HubDialog open onClose={onDismiss} dismissLocked={busy} busy={busy} size="sm" role="alertdialog"
      title={review === null ? messages.settings.accountBackupFinishImport : text.confirmTitle}
      description={review === null ? text.settingsOverwrite : text.confirmBody(holder)} closeLabel={messages.common.close}
      footer={<>
        <HubButton variant="secondary" disabled={busy} onClick={onDismiss}>{text.notNow}</HubButton>
        <HubButton variant="primary" state={busy ? "busy" : "idle"} disabled={busy || waitingForAsk} onClick={onConfirm}>
          {history !== null ? messages.common.retry : review === null ? messages.settings.accountBackupFinishImport : text.restore}
        </HubButton>
      </>}>
      {waitingForAsk && <p role="status">{text.askPending}</p>}
      {review !== null && <p>{text.settingsOverwrite}</p>}
      {history !== null && <p role="status">
        {messages.settings.accountBackupPartialHistory(history.entries, history.imported, history.refused)}
      </p>}
      {review?.newerKnown != null && (
        <p data-scope="restore-confirm" data-part="older" className="hub-has-scope hub-scope-restore-confirm hub-has-part hub-part-older">
          {text.olderCopy(review.newerKnown)}
        </p>
      )}
      {review !== null && <dl data-scope="restore-confirm" data-part="facts" className="hub-has-scope hub-scope-restore-confirm hub-has-part hub-part-facts">
        {fact(made === null ? text.confirmFound : text.confirmMade, formatDateTime(made ?? review.foundAtMs, localeTag))}
        {review.preview !== null && fact(text.confirmHolds, text.holds(review.preview.contacts, review.preview.spaces))}
      </dl>}
    </HubDialog>
  );
}

/** RT-2: the holders that answered the restore as friends; none is sent a request unless checked. */
function AnsweredFriends({ friends, onNotNow, onSend }: {
  friends: RestoreAnsweredFriend[];
  onNotNow(): void;
  onSend(keep: string[]): Promise<void>;
}) {
  const { messages } = useI18n();
  const text = messages.devices.restore;
  // Fail closed: nobody is checked until the person checks them.
  const [chosen, setChosen] = useState<ReadonlySet<string>>(() => new Set());
  const [busy, setBusy] = useState(false);
  return (
    <HubDialog open onClose={onNotNow} size="sm" title={text.answered.title} description={text.answered.lead}
      closeLabel={messages.common.close}
      footer={<>
        <HubButton variant="secondary" disabled={busy} onClick={onNotNow}>{text.notNow}</HubButton>
        <HubButton variant="primary" state={Boolean(busy) ? "busy" : "idle"} disabled={busy}
          onClick={() => { setBusy(true); void onSend([...chosen]).finally(() => setBusy(false)); }}>{text.answered.send}</HubButton>
      </>}>
      <ul data-scope="restore-devices" data-part="list" className="hub-has-scope hub-scope-restore-devices hub-has-part hub-part-list">
        {friends.map((friend) => (
          <li key={friend.accountId} data-scope="restore-devices" data-part="row"
            className="hub-has-scope hub-scope-restore-devices hub-has-part hub-part-row">
            <HubCheckbox checked={chosen.has(friend.accountId)} disabled={busy}
              label={<span data-scope="restore-devices" data-part="text" className="hub-has-scope hub-scope-restore-devices hub-has-part hub-part-text">
                <b dir="auto">{friend.name?.trim() || shortId(friend.accountId)}</b>
              </span>}
              onCheckedChange={(checked) => setChosen((current) => {
                const next = new Set(current);
                if (checked) next.add(friend.accountId); else next.delete(friend.accountId);
                return next;
              })} />
          </li>
        ))}
      </ul>
    </HubDialog>
  );
}
