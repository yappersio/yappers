import { publishInboxEvent } from "../../app/notifications/inboxPublisher";
// #32/#34: what a restore from the recovery words shows once the account is ready.
//
// 1. The backup step: while the backend's search holds the person (`restoreStepHolds`), a full page
//    says "Looking for your backup with trusted friends", then that it was found and installs, asks
//    for an unlock when the root does not open alone, or says the friends and Spaces are back.
//    "Continue without backup" lets the person go on at any time; the search keeps looking.
// 2. The device review: once the restore is through, a gentle notice "Remove unused devices"
//    with Review, never a dialog in the restore's way (Mac QA 2026-12-04). Review opens the
//    account's other devices with their platform and when they were last seen, the unused ones
//    pre-selected; "Remove selected" (asks first, one root signature) or "Keep all". A restore
//    that reloads to apply its settings leaves it to the unused-devices strip.
// 3. Later, anywhere: a copy found after "continue without backup" asks "<friend> keeps a copy of
//    your backup. Restore it?" with when the copy was made (else when it was found) and what it holds
//    (#64), and Restore and Not now (until the next start).
// 4. #59 "Get your backup from a trusted friend" (`AskFriendDialog`): on a device restored from the
//    recovery words it opens by itself once, over the restore step or at the first start after it,
//    until the person dismisses or finishes it; the restore step and Settings open it again.
// 5. Owner request 2026-11-06: Settings opens the same ask on every device. Outside a restore the
//    friend's copy installs nothing: the person sees what it would add (friends, Spaces, settings)
//    and confirms, and the merge only fills in what this device lacks. A copy that adds nothing
//    says so and is dropped.
// 6. RT-12: a found copy older than a backup the restore learned of never installs by itself; the
//    confirmation in 3 shows, during the backup step too, and says a newer backup exists.
// 7. RT-2: "These people answered as your friends": the holders that proved themselves to the
//    restore, each unchecked. "Send friend requests" re-links the checked ones and skips the rest;
//    "Not now" decides nothing, and the list shows again at the next start.
//
// The search's state is read at start and on account invalidations (every change of the search
// publishes one), and every 2 s while the step shows a running search. Reads never overlap.
//
// #65: the backend keeps an installed copy's status for the whole run, so a reload (the one that
// applies the installed settings, for one) used to walk the person through the installed step and
// the device step again. Each shows once per window session: the installed version the person went on
// from and the finished device review are kept in the account's session storage.

import { useEffect, useRef, useState } from "react";
import { useStore } from "zustand";

import {
  askFriendForRestoreBackup, confirmRestoreBackup, decideRestoreAnsweredFriends, declineFriendBackup, mergeFriendBackup, noteRestoreAttempt, removeDevices,
  restoreAnsweredFriends, restoreBackupAvailable, restoreBackupSearch, restoreDeviceReview, skipRestoreBackupSearch, type BackupMergeResult,
  type BackupMergeReview, type ContactSnapshot, type DeviceSnapshot, type OwnDeviceReview, type RestoreAnsweredFriend, type RestoreBackupSearch,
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
import { DeviceRemovalCue } from "../devices/DeviceRemovalCue";
import { deviceDisplayName } from "../devices/deviceModel";
import { completeBackupMerge, completeRestoreBackupInstall, unsetPreferenceDocuments } from "../settings/accountStateExport";

import { AskFriendDialog, type AskResult, type AskTarget } from "./AskFriendDialog";
import { BackupMergeFacts } from "./BackupMergeFacts";
import {
  closeRestoreAsk, dismissRestoreAsk, openRestoreAsk, restoreAskDismissed, restoreAskStore,
} from "./restoreAskStore";
import { startedEmptyRemembered, takeRecoverySource, type RecoverySource } from "../recovery/recoverySource";
import {
  askOffersItself, coalescedReads, liveReviewRows, mergeSummary, preselectedDevices, restorePollMs, restoreStepHolds, searchOpen,
  unusedDevices, unusedReviewRows, type MergeSummary, type RestorePhase,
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

/** The installed copy's omissions, kept across the reload that applies its settings. */
const OMISSIONS_KEY = "hub.restore.omissions.v1";
/** `<account>:<version>`: the installed copy the person went on from. */
const CONTINUED_KEY = "hub.restore.continued.v1";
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

function continuedVersion(accountId: string): string | null {
  const saved = readSession(CONTINUED_KEY);
  const prefix = `${accountId}:`;
  return saved !== null && saved.startsWith(prefix) ? saved.slice(prefix.length) : null;
}

interface RestoreOmissions {
  skipped: boolean;
  left: boolean;
}

export function RestoreOwner({ accountId }: { accountId: string }) {
  const password = useRootPassword(accountId);
  return (
    <>
      <RestoreOwnerBody accountId={accountId} requestPassword={password.request} />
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
  const setStatus = (next: RestoreBackupSearch) => {
    setLocalStatus(next);
    restoreAskStore.setState({ status: next });
  };
  const askOpen = useStore(restoreAskStore, (state) => state.open);
  const available = useStore(restoreAskStore, (state) => state.available);
  const [asking, setAsking] = useState(false);
  const contacts = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.contacts
      : NO_CONTACTS,
  );
  const [devices, setDevices] = useState<OwnDeviceReview[] | null>(null);
  const reload = useRef(false);
  const completed = useRef(false);
  // #179: the person chose Start empty; a later found copy is a bell item, never a blocking step.
  const [startedEmpty, setStartedEmpty] = useState(false);
  const startedEmptyRef = useRef(false);
  // A found copy the person said "Not now" to, by version, until the next start.
  const [deferred, setDeferred] = useState<string | null>(null);
  // RT-2: the holders that answered as friends, and whether the person said "Not now" to them.
  const [answered, setAnswered] = useState<RestoreAnsweredFriend[]>([]);
  const [answeredDeferred, setAnsweredDeferred] = useState(false);
  const phaseRef = useRef(phase);
  phaseRef.current = phase;

  // #59: Settings reads the search and whether the ask may show from here.
  useEffect(() => {
    restoreAskStore.setState({ accountId, available: false, status: null, open: false });
    let alive = true;
    restoreBackupAvailable().then((next) => {
      if (alive) restoreAskStore.setState({ available: next });
    }, () => undefined);
    return () => { alive = false; };
  }, [accountId]);

  // One answer of the search, read or returned by a command: shown, announced, and an installed
  // copy's settings put in place once.
  const acceptStatus = useRef<(next: RestoreBackupSearch) => Promise<void>>(async () => undefined);
  acceptStatus.current = async (next) => {
    setStatus(next);
    if (next.kind === "found" || next.kind === "confirm_install" || next.kind === "installed") publishInboxEvent(accountId, {
      id: `backup-found:${next.version}`, kind: "backupFound", at: Date.now(), actor: "", context: next.kind === "confirm_install" ? next.holderName ?? "" : "",
      source: { type: "status", key: `backup-found:${next.version}`, route: "/settings/privacy?tab=security" }, ext: {},
    });
    if (phaseRef.current === "idle" && !startedEmptyRef.current && restoreStepHolds(next, continuedVersion(accountId))) setPhase("backup");
    if (next.kind === "searching" && next.deviceSynced && phaseRef.current === "backup") {
      // A device sync has no export preferences to install. Keep the
      // backup listener alive in case a verified copy follows.
      await toDevices();
    }
    if (next.kind === "installed" && !completed.current) {
      completed.current = true;
      try {
        reload.current = await completeRestoreBackupInstall(accountId, next);
        announceRestoreOmissions(next, reload.current);
      } catch {
        // The import resumes at the next start (`resume_account_backup_import`).
      }
    }
  };

  // The newest effect's read; `readStatus` runs it one at a time across effect restarts.
  const latestRead = useRef<() => Promise<void>>(async () => undefined);
  const [readStatus] = useState(() => coalescedReads(() => latestRead.current()));
  useEffect(() => {
    let alive = true;
    latestRead.current = async () => {
      let next: RestoreBackupSearch;
      try {
        next = await restoreBackupSearch();
      } catch {
        return;
      }
      if (!alive) return;
      await acceptStatus.current(next);
      try {
        const friends = await restoreAnsweredFriends();
        if (alive) setAnswered(friends);
      } catch {
        // Read again at the next account change.
      }
    };
    void readStatus();
    let unlisten: (() => void) | null = null;
    void listenForInvalidations((event) => {
      if (event.accountId !== null && event.accountId !== accountId) return;
      if (event.full || event.scopes.some((scope) => scope.kind === "account")) void readStatus();
    }).then((stop) => {
      if (!alive) { stop(); return; }
      unlisten = stop;
      // A change between the first read and the subscription.
      void readStatus();
    }, () => undefined);
    return () => { alive = false; unlisten?.(); };
  }, [accountId, readStatus]);
  const pollMs = restorePollMs(phase, status, asking);
  useEffect(() => {
    if (pollMs === null) return;
    const timer = window.setInterval(() => void readStatus(), pollMs);
    return () => window.clearInterval(timer);
  }, [pollMs, readStatus]);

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
    if (chosenSource.current === "friend") {
      if (!available) return;
      offered.current = true;
      openRestoreAsk();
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

  async function askFriend(target: AskTarget): Promise<AskResult> {
    setAsking(true);
    try {
      const password = await rootPasswordForAction();
      if (password === null) return { errorCode: "app_password_current_required" };
      const result = await askFriendForRestoreBackup(
        "code" in target ? { code: target.code } : { accountId: target.accountId },
        password,
      );
      await acceptStatus.current(result.status);
      if (result.outcome === "review" && result.review !== null) {
        const summary = mergeSummary(result.review, unsetPreferenceDocuments(accountId, result.review.documents));
        if (summary === null) {
          void declineFriendBackup().catch(() => undefined);
          return { nothing: result.review };
        }
        closeAsk();
        void confirmMerge(result.review, summary);
        return { outcome: "review" };
      }
      // Outside a restore no found copy waits for an unlock: the account key did not open here.
      if (result.outcome === "needs_unlock" && !searchOpen(result.status)) return { errorCode: "device_admin_unavailable" };
      // Closed while it ran: the result still says what came back.
      if (!restoreAskStore.getState().open && result.status.kind === "installed") {
        toast.show({ tone: "positive", title: messages.devices.restore.ask.back(result.status.contacts, result.status.spaces), dedupeKey: "restore-ask" });
      }
      return { outcome: result.outcome };
    } catch (error) {
      return { errorCode: commandErrorCode(error) };
    } finally {
      setAsking(false);
    }
  }
  async function unlockAsked(): Promise<RestoreBackupSearch | null> {
    try {
      const password = await rootPasswordForAction();
      if (password === null) return null;
      const next = await confirmRestoreBackup(true, password);
      await acceptStatus.current(next);
      return next;
    } catch (error) {
      toast.show({ tone: "danger", title: messages.devices.error(commandErrorCode(error)), dedupeKey: "restore-confirm" });
      return null;
    }
  }
  function closeAsk() {
    dismissRestoreAsk(accountId);
    closeRestoreAsk();
  }
  // Owner request 2026-11-06: the reviewed copy merges only once the person confirms.
  async function confirmMerge(review: BackupMergeReview, summary: MergeSummary) {
    const merge = messages.devices.restore.ask.merge;
    const answer = await confirm<BackupMergeResult>({
      title: merge.title,
      description: merge.description,
      details: <BackupMergeFacts review={review} summary={summary} />,
      confirmLabel: merge.confirm,
      action: async () => {
        try {
          return { ok: true, value: await mergeFriendBackup() };
        } catch (error) {
          return { ok: false, message: messages.devices.error(commandErrorCode(error)) };
        }
      },
    });
    if (answer.status !== "confirmed") {
      void declineFriendBackup().catch(() => undefined);
      return;
    }
    if (answer.value === undefined) return;
    const merged = answer.value;
    const filled = completeBackupMerge(accountId, merged);
    toast.show({
      tone: "positive",
      title: merge.added(merged.contacts + merged.contactsWaiting, merged.spaces, filled.settings),
      dedupeKey: "backup-merge",
      ...(filled.reload ? { action: { label: messages.settings.accountBackupImportRestart, onAction() { window.location.reload(); } } } : {}),
    });
    if (merged.settingsSkipped.length > 0) {
      toast.show({ tone: "warning", title: messages.settings.accountBackupSettingsSkipped, dedupeKey: "backup-merge-skipped" });
    }
  }
  function finishAsk() {
    closeAsk();
    const current = restoreAskStore.getState().status;
    if (current?.kind === "installed") writeSession(CONTINUED_KEY, `${accountId}:${current.version}`);
    void toDevices();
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
  // The same live source as the unused-devices strip: this account's devices, by device and generation.
  const liveUnused = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      && state.loadState.snapshot.account.accountId === accountId
      ? unusedDevices(state.loadState.snapshot.account.devices.items).map((device) => `${device.deviceId}:${device.deviceGeneration}`).join(",")
      : null);
  useEffect(() => {
    if (reviewToast.current === null) return;
    const live = liveDevicesOf(accountId);
    if (live !== null && unusedReviewRows(reviewRows.current, live).length === 0) dismissReview.current();
  }, [accountId, liveUnused]);

  async function toDevices() {
    finish();
    // #65: the person went on from the restore step: no prompt of this restore offers itself again.
    void noteRestoreAttempt(null, true).catch(() => undefined);
    if (reload.current || readSession(REVIEWED_KEY) === accountId) return;
    let others: OwnDeviceReview[];
    try {
      // Only devices the account still lets act: a removed one never comes back here.
      others = await restoreDeviceReview();
    } catch {
      return;
    }
    const live = liveDevicesOf(accountId);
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
          dismissReview.current();
          // The list as it is now, not as it was when the notice appeared.
          void restoreDeviceReview().then((current) => {
            const rows = liveReviewRows(current, liveDevicesOf(accountId));
            if (rows.length === 0) return;
            setDevices(rows);
            setPhase("devices");
          }, () => undefined);
        },
      },
    });
  }
  function finishDevices() {
    writeSession(REVIEWED_KEY, accountId);
    dismissReviewToast();
    finish();
  }
  function finish() {
    setPhase("done");
    if (reload.current) window.location.reload();
  }

  if (askOpen && phase !== "devices" && !startedEmpty) {
    return <AskFriendDialog status={status} friends={contacts.filter((contact) => contact.state === "accepted")}
      onAsk={askFriend} onUnlock={unlockAsked} onDone={finishAsk} onClose={closeAsk} />;
  }
  if (!startedEmpty && phase === "backup" && status !== null && !(status.kind === "searching" && status.deviceSynced)) {
    return <BackupStep status={status} onAsk={available ? openRestoreAsk : undefined} onSkip={async () => {
      // Skipping is the person's "start fresh": a later backup may replace the old copies.
      const text = messages.devices.restore;
      const answer = await confirm({ title: text.skipTitle, description: text.skipDescription,
        confirmLabel: text.continueWithoutBackup, tone: "danger" });
      if (answer.status !== "confirmed") return;
      // U1: leave only once the choice is saved; a failed save keeps this step.
      try {
        await skipRestoreBackupSearch();
      } catch (error) {
        toast.show({ tone: "danger", title: messages.devices.error(commandErrorCode(error)), dedupeKey: "restore-skip" });
        return;
      }
      void toDevices();
    }}
      onContinue={() => {
        if (status.kind === "installed") writeSession(CONTINUED_KEY, `${accountId}:${status.version}`);
        void toDevices();
      }} onUnlock={async () => {
        const password = await rootPasswordForAction();
        if (password !== null) await acceptStatus.current(await confirmRestoreBackup(true, password));
      }} />;
  }
  if (phase === "devices" && devices !== null) return <DevicesStep accountId={accountId} devices={devices} onDone={finishDevices} />;
  // RT-12: a copy older than a known newer backup waits for the person even during the backup step.
  if (!startedEmpty && status?.kind === "confirm_install" && deferred !== status.version
    && (phase !== "backup" || status.newerKnown !== null)) {
    return <ConfirmInstall status={status} onAnswer={async (install) => {
      if (!install) { setDeferred(status.version); return; }
      try {
        const password = await rootPasswordForAction();
        if (password === null) return;
        const next = await confirmRestoreBackup(true, password);
        setStatus(next);
        if (next.kind === "installed" && !completed.current) {
          completed.current = true;
          const reloadNow = await completeRestoreBackupInstall(accountId, next);
          announceRestoreOmissions(next, reloadNow);
          if (reloadNow) window.location.reload();
        }
      } catch (error) {
        toast.show({ tone: "danger", title: messages.devices.error(commandErrorCode(error)), dedupeKey: "restore-confirm" });
      }
    }} />;
  }
  if (answered.length > 0 && !answeredDeferred && phase !== "backup" && phase !== "devices") {
    return <AnsweredFriends friends={answered} onNotNow={() => setAnsweredDeferred(true)} onSend={async (keep) => {
      const skip = answered.map((friend) => friend.accountId).filter((id) => !keep.includes(id));
      try {
        await decideRestoreAnsweredFriends(keep, skip);
        setAnswered([]);
        void readStatus();
      } catch (error) {
        toast.show({ tone: "danger", title: messages.devices.error(commandErrorCode(error)), dedupeKey: "restore-answered" });
      }
    }} />;
  }
  return null;
}

function BackupStep({ status, onAsk, onSkip, onContinue, onUnlock }: {
  status: RestoreBackupSearch;
  /** #59: opens "Get your backup from a trusted friend"; absent when this device may not ask. */
  onAsk?: () => void;
  onSkip(): void;
  onContinue(): void;
  onUnlock(): Promise<void>;
}) {
  const { messages } = useI18n();
  const text = messages.devices.restore;
  const [unlocking, setUnlocking] = useState(false);
  const installed = status.kind === "installed" ? status : null;
  const device = status.kind === "searching" ? status.deviceName : null;
  const footer = installed !== null
    ? <HubButton variant="primary" onClick={onContinue}>{text.continue}</HubButton>
    : <>
      <HubButton variant="secondary" onClick={onSkip}>{text.continueWithoutBackup}</HubButton>
      {!device && onAsk !== undefined && (status.kind === "searching" || status.kind === "asking") && (
        <HubButton variant="primary" onClick={onAsk}>{text.askFriend}</HubButton>
      )}
      {status.kind === "needs_unlock" && (
        <HubButton variant="primary" state={Boolean(unlocking) ? "busy" : "idle"} disabled={unlocking}
          onClick={() => { setUnlocking(true); void onUnlock().finally(() => setUnlocking(false)); }}>{text.restore}</HubButton>
      )}
    </>;
  return (
    <HubStatusDialog
      open
      onClose={installed !== null ? onContinue : onSkip}
      size="md"
      title={text.title}
      closeLabel={messages.common.close}
      step={installed !== null ? text.installed : status.kind === "found" ? text.found
        : status.kind === "needs_unlock" ? text.needsUnlock : device ? text.connectingDevice(device) : text.searching}
      result={installed === null ? null
        : text.installedDetail(installed.contacts, installed.spaces, installed.contactsWaiting, installed.contactsFailed)}
      tip={installed === null && !device ? { label: messages.common.details, children: text.searchingDetail } : undefined}
      footer={footer}
    />
  );
}

function DevicesStep({ accountId, devices: reviewed, onDone }: { accountId: string; devices: OwnDeviceReview[]; onDone(): void }) {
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
  // #66: a device removed meanwhile (here, on the Devices page or by a sibling) leaves the list; a
  // failed removal stays for its retry.
  const devices = liveReviewRows(reviewed, liveDevices);
  const [chosen, setChosen] = useState(() => {
    const initial = preselectedDevices(devices);
    for (const device of devices) if (removalOf(device) !== null) initial.delete(device.deviceId);
    return initial;
  });
  const [busy, setBusy] = useState(false);
  const named = devices.map((device) => ({ ...device, isLocal: false }));
  const now = Date.now();
  const seen = (atMs: number | null) => {
    if (atMs === null) return text.notSeen;
    const ago = lastSeenAgo(now, atMs);
    return text.lastSeen(ago === "now" ? new Intl.RelativeTimeFormat(localeTag, { numeric: "auto" }).format(0, "second")
      : new Intl.RelativeTimeFormat(localeTag, { numeric: "auto" }).format(-ago.value, ago.unit));
  };
  const failed = devices.filter((device) => removalOf(device) === "failed");
  const hasRemoval = devices.some((device) => removalOf(device) !== null);
  const chosenCount = devices.filter((device) => chosen.has(device.deviceId)).length;
  const resolved = devices.length === 0 && !busy;
  const done = useRef(onDone);
  done.current = onDone;
  useEffect(() => { if (resolved) done.current(); }, [resolved]);

  async function runRemoval(targets: OwnDeviceReview[], closeWhenDone: boolean) {
    if (targets.length === 0) return;
    setBusy(true);
    try {
      const secret = await password.request();
      if (secret === null) return;
      const result = await removeDevices(
        targets.map(({ deviceId, deviceGeneration }) => ({ deviceId, deviceGeneration })),
        secret === "" ? undefined : secret,
      );
      if (result.snapshot !== null) canonicalStore.getState().acceptSnapshot(result.snapshot);
      if (result.removed > 0) toast.show({ tone: "positive", title: text.removed(result.removed), dedupeKey: "restore-removed" });
      if (result.incomplete) toast.show({ tone: "warning", title: text.removeIncomplete, dedupeKey: "restore-remove-incomplete" });
      setChosen((current) => {
        const next = new Set(current);
        for (const device of targets) next.delete(device.deviceId);
        return next;
      });
      const after = result.snapshot !== null && result.snapshot.account.state === "ready"
        ? result.snapshot.account.devices.items
        : projectionDevices;
      // A removal still running (removing or publishing) stays on its row; only a finished one closes.
      if (closeWhenDone && !targets.some((device) => removalIn(after, device) !== null)) onDone();
    } catch (error) {
      toast.show({ tone: "danger", title: messages.devices.error(commandErrorCode(error)), dedupeKey: "restore-remove-failed" });
    } finally {
      setBusy(false);
    }
  }

  async function remove() {
    const picked = devices.filter((device) => chosen.has(device.deviceId));
    if (picked.length === 0) return;
    const answer = await confirm({ title: text.removeTitle(picked.length), description: text.removeDescription,
      confirmLabel: text.removeSelected(picked.length), tone: "danger" });
    if (answer.status !== "confirmed") return;
    await runRemoval(picked, true);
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
          const name = deviceDisplayName({ ...device, isLocal: false }, named, messages.devices);
          const platform = device.platform === null ? null : (text.platform[device.platform] ?? device.platform);
          const removal = removalOf(device);
          return (
            <li key={device.deviceId} data-scope="restore-devices" data-part="row" data-unused={device.unused || undefined}
              data-removal={removal ?? undefined}
              className="hub-has-scope hub-scope-restore-devices hub-has-part hub-part-row">
              <HubCheckbox checked={chosen.has(device.deviceId)} disabled={busy || removal !== null}
                label={<span data-scope="restore-devices" data-part="text" className="hub-has-scope hub-scope-restore-devices hub-has-part hub-part-text">
                  <b dir="auto">{platform === null ? name : `${name} · ${platform}`}</b>
                  {removal === null
                    ? <span data-type="caption">{seen(device.lastSeenMs)}</span>
                    : <DeviceRemovalCue removal={removal} />}
                </span>}
                onCheckedChange={(checked) => setChosen((current) => {
                  const next = new Set(current);
                  if (checked) next.add(device.deviceId); else next.delete(device.deviceId);
                  return next;
                })} />
            </li>
          );
        })}
      </ul>
    </HubDialog>
    {password.prompt}
    </>
  );
}

function ConfirmInstall({ status, onAnswer }: {
  status: Extract<RestoreBackupSearch, { kind: "confirm_install" }>;
  onAnswer(install: boolean): Promise<void>;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.devices.restore;
  const [busy, setBusy] = useState(false);
  // #64: the holder by name, never by id; the copy's own date, else when it was found.
  const holder = status.holderName?.trim() || null;
  const made = status.preview?.createdAtMs ?? null;
  const fact = (label: string, value: string) => (
    <div data-scope="restore-confirm" data-part="fact" className="hub-has-scope hub-scope-restore-confirm hub-has-part hub-part-fact">
      <dt data-type="caption">{label}</dt>
      <dd>{value}</dd>
    </div>
  );
  return (
    <HubDialog open onClose={() => void onAnswer(false)} size="sm" role="alertdialog" title={text.confirmTitle}
      description={text.confirmBody(holder)} closeLabel={messages.common.close}
      footer={<>
        <HubButton variant="secondary" disabled={busy} onClick={() => void onAnswer(false)}>{text.notNow}</HubButton>
        <HubButton variant="primary" state={Boolean(busy) ? "busy" : "idle"} disabled={busy}
          onClick={() => { setBusy(true); void onAnswer(true).finally(() => setBusy(false)); }}>{text.restore}</HubButton>
      </>}>
      {status.newerKnown !== null && (
        <p data-scope="restore-confirm" data-part="older" className="hub-has-scope hub-scope-restore-confirm hub-has-part hub-part-older">
          {text.olderCopy(status.newerKnown)}
        </p>
      )}
      <dl data-scope="restore-confirm" data-part="facts" className="hub-has-scope hub-scope-restore-confirm hub-has-part hub-part-facts">
        {fact(made === null ? text.confirmFound : text.confirmMade, formatDateTime(made ?? status.foundAtMs, localeTag))}
        {status.preview !== null && fact(text.confirmHolds, text.holds(status.preview.contacts, status.preview.spaces))}
      </dl>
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
