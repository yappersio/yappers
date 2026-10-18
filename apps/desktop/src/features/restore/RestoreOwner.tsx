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
// The search's state is read every 2 s while the step shows, and otherwise at start, on account
// invalidations and every minute.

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
import { deviceLabel } from "../devices/deviceModel";
import { completeRestoreBackupInstall } from "../settings/accountStateExport";

import { preselectedDevices, restoreStepHolds } from "./restoreModel";

const STEP_POLL_MS = 2_000;
const IDLE_POLL_MS = 60_000;

type Phase = "idle" | "backup" | "devices" | "done";

export function RestoreOwner({ accountId }: { accountId: string }) {
  const { messages } = useI18n();
  const [phase, setPhase] = useState<Phase>("idle");
  const [status, setStatus] = useState<RestoreBackupSearch | null>(null);
  const [devices, setDevices] = useState<OwnDeviceReview[] | null>(null);
  const reload = useRef(false);
  const completed = useRef(false);
  // A found copy the person said "Not now" to, by version, until the next start.
  const [deferred, setDeferred] = useState<string | null>(null);
  const phaseRef = useRef(phase);
  phaseRef.current = phase;

  useEffect(() => {
    let alive = true;
    const read = async () => {
      let next: RestoreBackupSearch;
      try {
        next = await restoreBackupSearch();
      } catch {
        return;
      }
      if (!alive) return;
      setStatus(next);
      if (phaseRef.current === "idle" && restoreStepHolds(next)) setPhase("backup");
      if (next.kind === "installed" && !completed.current) {
        completed.current = true;
        try {
          reload.current = await completeRestoreBackupInstall(accountId, next);
        } catch {
          // The import resumes at the next start (`resume_account_backup_import`).
        }
      }
    };
    void read();
    const timer = window.setInterval(() => void read(), phaseRef.current === "backup" ? STEP_POLL_MS : IDLE_POLL_MS);
    let unlisten: (() => void) | null = null;
    void listenForInvalidations((event) => {
      if (event.accountId !== null && event.accountId !== accountId) return;
      if (event.full || event.scopes.some((scope) => scope.kind === "account")) void read();
    }).then((stop) => { if (alive) unlisten = stop; else stop(); }, () => undefined);
    return () => { alive = false; window.clearInterval(timer); unlisten?.(); };
  }, [accountId, phase]);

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
          if (await completeRestoreBackupInstall(accountId, next)) window.location.reload();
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
          {installed !== null ? text.installedDetail(installed.contacts, installed.spaces) : text.searchingDetail}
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
          const name = device.name ?? deviceLabel(device.deviceId);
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
  const holder = status.holderName?.trim() || deviceLabel(status.holderAccount);
  return (
    <HubDialog open onClose={() => void onAnswer(false)} size="sm" role="alertdialog" title={text.confirmTitle}
      description={text.confirmBody(holder, formatDateTime(status.foundAtMs, localeTag))} closeLabel={messages.common.close}
      footer={<>
        <HubButton variant="secondary" disabled={busy} onClick={() => void onAnswer(false)}>{text.notNow}</HubButton>
        <HubButton variant="primary" busy={busy} disabled={busy}
          onClick={() => { setBusy(true); void onAnswer(true).finally(() => setBusy(false)); }}>{text.restore}</HubButton>
      </>} />
  );
}
