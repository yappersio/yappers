import { publishInboxEvent } from "../../app/notifications/inboxPublisher";
// #32/#34: what a restore from the recovery words shows once the account is ready.
//
// 1. The backup step: while the backend's search holds the person (`restoreStepHolds`), a full page
//    says "Looking for your backup with trusted friends", then that it was found and installs, asks
//    for an unlock when the root does not open alone, or says the friends and Spaces are back.
//    "Continue without backup" lets the person go on at any time; the search keeps looking.
// 2. The device step: "Remove devices you no longer use", the account's other devices with their
//    platform and when they were last seen, the unused ones pre-selected; "Remove selected" (asks
//    first, one root signature) or "Keep all".
// 3. Later, anywhere: a copy found after "continue without backup" asks "Your backup was found at
//    <friend> (<date>). Restore it?" with Restore and Not now (until the next start).
//
// The search's state is read at start and on account invalidations (every change of the search
// publishes one), and every 2 s while the step shows a running search. Reads never overlap.

import { useEffect, useRef, useState } from "react";

import {
  confirmRestoreBackup, removeDevices, restoreBackupSearch, restoreDeviceReview, skipRestoreBackupSearch,
  type OwnDeviceReview, type RestoreBackupSearch,
} from "../../bridge/backend";
import { commandErrorCode } from "../../bridge/commandErrors";
import { listenForInvalidations } from "../../bridge/stateEvents";
import { formatDateTime } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { lastSeenAgo } from "../../shared/presence/personPresence";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCheckbox } from "../../shared/ui/primitive/HubCheckbox";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { deviceDisplayName, deviceLabel } from "../devices/deviceModel";
import { completeRestoreBackupInstall } from "../settings/accountStateExport";

import { coalescedReads, preselectedDevices, restorePollMs, restoreStepHolds, type RestorePhase } from "./restoreModel";

/** The installed copy's omissions, kept across the reload that applies its settings. */
const OMISSIONS_KEY = "hub.restore.omissions.v1";

interface RestoreOmissions {
  skipped: boolean;
  left: boolean;
}

export function RestoreOwner({ accountId }: { accountId: string }) {
  const { messages } = useI18n();
  const [phase, setPhase] = useState<RestorePhase>("idle");
  const [status, setStatus] = useState<RestoreBackupSearch | null>(null);
  const [devices, setDevices] = useState<OwnDeviceReview[] | null>(null);
  const reload = useRef(false);
  const completed = useRef(false);
  // A found copy the person said "Not now" to, by version, until the next start.
  const [deferred, setDeferred] = useState<string | null>(null);
  const phaseRef = useRef(phase);
  phaseRef.current = phase;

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
      setStatus(next);
      if (next.kind === "found" || next.kind === "confirm_install" || next.kind === "installed") publishInboxEvent(accountId, {
        id: `backup-found:${next.version}`, kind: "backupFound", at: Date.now(), actor: "", context: next.kind === "confirm_install" ? next.holderName ?? "" : "",
        source: { type: "status", key: `backup-found:${next.version}`, route: "/settings/privacy" }, ext: {},
      });
      if (phaseRef.current === "idle" && restoreStepHolds(next)) setPhase("backup");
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
  const pollMs = restorePollMs(phase, status);
  useEffect(() => {
    if (pollMs === null) return;
    const timer = window.setInterval(() => void readStatus(), pollMs);
    return () => window.clearInterval(timer);
  }, [pollMs, readStatus]);

  // What the installed copy could not bring back yet: settings that did not apply, and signed
  // records that wait for a friend or device to sync them. Before a reload, it waits in
  // sessionStorage and shows once after it.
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
      window.sessionStorage.setItem(OMISSIONS_KEY, JSON.stringify(omissions));
    } catch {
      showRestoreOmissions(omissions);
    }
  }
  const showOmissions = useRef(showRestoreOmissions);
  showOmissions.current = showRestoreOmissions;
  useEffect(() => {
    let saved: string | null = null;
    try {
      saved = window.sessionStorage.getItem(OMISSIONS_KEY);
      window.sessionStorage.removeItem(OMISSIONS_KEY);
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

  async function toDevices() {
    setPhase("devices");
    try {
      const others = await restoreDeviceReview();
      if (others.length === 0) finish();
      else setDevices(others);
    } catch {
      finish();
    }
  }
  function finish() {
    setPhase("done");
    if (reload.current) window.location.reload();
  }

  if (phase === "backup" && status !== null) {
    return <BackupStep status={status} onSkip={() => { void skipRestoreBackupSearch().catch(() => undefined); void toDevices(); }}
      onContinue={() => void toDevices()} onUnlock={async () => setStatus(await confirmRestoreBackup(true))} />;
  }
  if (phase === "devices" && devices !== null) return <DevicesStep devices={devices} onDone={finish} />;
  if (status?.kind === "confirm_install" && deferred !== status.version && phase !== "backup") {
    return <ConfirmInstall status={status} onAnswer={async (install) => {
      if (!install) { setDeferred(status.version); return; }
      try {
        const next = await confirmRestoreBackup(true);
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
  return null;
}

function BackupStep({ status, onSkip, onContinue, onUnlock }: {
  status: RestoreBackupSearch;
  onSkip(): void;
  onContinue(): void;
  onUnlock(): Promise<void>;
}) {
  const { messages } = useI18n();
  const text = messages.devices.restore;
  const [unlocking, setUnlocking] = useState(false);
  const installed = status.kind === "installed" ? status : null;
  const footer = installed !== null
    ? <HubButton variant="primary" onClick={onContinue}>{text.continue}</HubButton>
    : <>
      <HubButton variant="secondary" onClick={onSkip}>{text.continueWithoutBackup}</HubButton>
      {status.kind === "needs_unlock" && (
        <HubButton variant="primary" busy={unlocking} disabled={unlocking}
          onClick={() => { setUnlocking(true); void onUnlock().finally(() => setUnlocking(false)); }}>{text.restore}</HubButton>
      )}
    </>;
  return (
    <HubDialog open onClose={installed !== null ? onContinue : onSkip} size="md" title={text.title} closeLabel={messages.common.close}
      contentProps={{ "data-mobile-page": "", "data-restore-step": "backup" }} footer={footer}>
      <div data-scope="restore-step" data-part="body" data-status={status.kind} className="hub-has-scope hub-scope-restore-step hub-has-part hub-part-body">
        {installed === null && status.kind !== "needs_unlock" && <HubSpinner size={24} />}
        <h3 data-scope="restore-step" data-part="heading" className="hub-has-scope hub-scope-restore-step hub-has-part hub-part-heading" role="status">
          {installed !== null ? text.installed : status.kind === "found" ? text.found : status.kind === "needs_unlock" ? text.needsUnlock : text.searching}
        </h3>
        <p data-scope="restore-step" data-part="detail" className="hub-has-scope hub-scope-restore-step hub-has-part hub-part-detail">
          {installed !== null ? text.installedDetail(installed.contacts, installed.spaces, installed.contactsWaiting, installed.contactsFailed) : text.searchingDetail}
        </p>
      </div>
    </HubDialog>
  );
}

function DevicesStep({ devices, onDone }: { devices: OwnDeviceReview[]; onDone(): void }) {
  const { messages, localeTag } = useI18n();
  const text = messages.devices.restore;
  const confirm = useConfirm();
  const [chosen, setChosen] = useState(() => preselectedDevices(devices));
  const [busy, setBusy] = useState(false);
  const named = devices.map((device) => ({ ...device, isLocal: false }));
  const now = Date.now();
  const seen = (atMs: number | null) => {
    if (atMs === null) return text.notSeen;
    const ago = lastSeenAgo(now, atMs);
    return text.lastSeen(ago === "now" ? new Intl.RelativeTimeFormat(localeTag, { numeric: "auto" }).format(0, "second")
      : new Intl.RelativeTimeFormat(localeTag, { numeric: "auto" }).format(-ago.value, ago.unit));
  };

  async function remove() {
    const picked = devices.filter((device) => chosen.has(device.deviceId));
    const answer = await confirm({ title: text.removeTitle(picked.length), description: text.removeDescription,
      confirmLabel: text.removeSelected(picked.length), tone: "danger" });
    if (answer.status !== "confirmed") return;
    setBusy(true);
    try {
      const result = await removeDevices(picked.map(({ deviceId, deviceGeneration }) => ({ deviceId, deviceGeneration })));
      if (result.snapshot !== null) canonicalStore.getState().acceptSnapshot(result.snapshot);
      if (result.removed > 0) toast.show({ tone: "positive", title: text.removed(result.removed), dedupeKey: "restore-removed" });
      if (result.incomplete) toast.show({ tone: "warning", title: text.removeIncomplete, dedupeKey: "restore-remove-incomplete" });
      onDone();
    } catch (error) {
      setBusy(false);
      toast.show({ tone: "danger", title: messages.devices.error(commandErrorCode(error)), dedupeKey: "restore-remove-failed" });
    }
  }

  return (
    <HubDialog open onClose={onDone} size="md" title={text.reviewTitle} description={text.reviewLead} closeLabel={messages.common.close}
      contentProps={{ "data-mobile-page": "", "data-restore-step": "devices" }}
      footer={<>
        <HubButton variant="secondary" disabled={busy} onClick={onDone}>{text.keepAll}</HubButton>
        <HubButton variant="danger" busy={busy} disabled={busy || chosen.size === 0} onClick={() => void remove()}>
          {text.removeSelected(chosen.size)}
        </HubButton>
      </>}>
      <ul data-scope="restore-devices" data-part="list" className="hub-has-scope hub-scope-restore-devices hub-has-part hub-part-list">
        {devices.map((device) => {
          const name = deviceDisplayName({ ...device, isLocal: false }, named, messages.devices);
          const platform = device.platform === null ? null : (text.platform[device.platform] ?? device.platform);
          return (
            <li key={device.deviceId} data-scope="restore-devices" data-part="row" data-unused={device.unused || undefined}
              className="hub-has-scope hub-scope-restore-devices hub-has-part hub-part-row">
              <HubCheckbox checked={chosen.has(device.deviceId)} disabled={busy}
                label={<span data-scope="restore-devices" data-part="text" className="hub-has-scope hub-scope-restore-devices hub-has-part hub-part-text">
                  <b dir="auto">{platform === null ? name : `${name} · ${platform}`}</b>
                  <span data-type="caption">{seen(device.lastSeenMs)}</span>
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
  );
}

function ConfirmInstall({ status, onAnswer }: {
  status: Extract<RestoreBackupSearch, { kind: "confirm_install" }>;
  onAnswer(install: boolean): Promise<void>;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.devices.restore;
  const [busy, setBusy] = useState(false);
  const holder = status.holderName?.trim() || (status.holderAccount ? deviceLabel(status.holderAccount) : null);
  return (
    <HubDialog open onClose={() => void onAnswer(false)} size="sm" role="alertdialog" title={text.confirmTitle}
      description={holder ? text.confirmBody(holder, formatDateTime(status.foundAtMs, localeTag)) : text.confirmPendingBody} closeLabel={messages.common.close}
      footer={<>
        <HubButton variant="secondary" disabled={busy} onClick={() => void onAnswer(false)}>{text.notNow}</HubButton>
        <HubButton variant="primary" busy={busy} disabled={busy}
          onClick={() => { setBusy(true); void onAnswer(true).finally(() => setBusy(false)); }}>{text.restore}</HubButton>
      </>} />
  );
}
