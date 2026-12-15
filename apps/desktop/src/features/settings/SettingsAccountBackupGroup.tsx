import { applyBackupBuddyStatus } from "../backup/backupBuddyStore";
import { useRootPassword } from "../lock/useRootPassword";
import { backupBuddyStore, openBackupBuddy, refreshBackupBuddies } from "../backup/backupBuddyStore";
import { useStore } from "zustand";
import { useEffect, useRef, useState } from "react";
import type { ContactSnapshot } from "../../bridge/backend";
import { commandErrorCode } from "../../bridge/backend";
import { formatBytes } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { lastSeenAgo } from "../../shared/presence/personPresence";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { openRestoreAsk, restoreAskStore } from "../restore/restoreAskStore";
import { searchSummary } from "../restore/restoreModel";
import { SettingsGroup, SettingsResult, SettingsRow } from "./SettingsPage";
import {
  backUpToBuddies, discardIncompleteHistory, exportAccountBackup, importAccountBackup, resumeAccountBackupImport,
  setBackupBuddies, setBackupFriendsEnabled,
  type AccountBackupImportResult, type AccountBackupStatus, type AccountExportResult, type BackupBuddyStatus,
} from "./accountStateExport";
import { HubTermTip } from "../../shared/ui/primitive/HubInfoTip";
import { backupStatusDetails, backupTrustNotice, buddyProtection, partialSaveWarning } from "../backup/backupBuddyModel";

const NO_CONTACTS: readonly ContactSnapshot[] = [];
const FRIEND_PAGE = 100;

export function BackupExportResult({ result }: { result: AccountExportResult }) {
  const { messages: { settings } } = useI18n();
  if (result.kind === "cancelled") return null;
  if (result.kind === "failed") {
    const partial = partialSaveWarning(result.code);
    return <SettingsResult tone={partial === null ? "error" : "warning"}>
      {partial === null ? settings.accountBackupFailed(result.code) : settings.accountBackupWarnings[partial]}
    </SettingsResult>;
  }
  return <SettingsResult tone={result.durable ? "success" : "warning"}>
    {result.durable ? settings.accountBackupSaved(result.destination) : settings.accountBackupDurabilityUnconfirmed(result.destination)}
  </SettingsResult>;
}

function relativeAgo(nowMs: number, atMs: number, localeTag: string): string | null {
  const ago = lastSeenAgo(nowMs, atMs);
  if (ago === "now") return null;
  return new Intl.RelativeTimeFormat(localeTag, { numeric: "auto", style: "long" }).format(-ago.value, ago.unit);
}

type Outcome<T> = { ok: true; value: T } | { ok: false; code: string };

function settled<T>(promise: Promise<T>): Promise<Outcome<T>> {
  return promise.then((value) => ({ ok: true as const, value }), (error: unknown) => ({ ok: false as const, code: commandErrorCode(error) }));
}

/** Persist the account-bound choice before any optional withdrawal prompt. */
export async function turnOffFriendBackups(
  accountId: string, apply: (status: AccountBackupStatus) => void,
  requestPassword: () => Promise<string | null>, current: () => boolean,
) {
  const stopped = await setBackupBuddies(accountId, [], false, "");
  if (!current()) return null;
  apply(stopped.status);
  if (stopped.status.enabled || !backupStatusDetails(stopped.status).unsigned) return null;
  const secret = await requestPassword();
  if (!secret || !current()) return null;
  return setBackupBuddies(accountId, [], false, secret);
}

/**
 * The account backup (P-ACCOUNT-BACKUP): the no-guarantee warning, the unlock password a root
 * signature needs, a fresh backup for the trusted friends, the export file and its import, and
 * the backup buddies -- accepted friends this account trusts with an encrypted copy. "Get my backup"
 * opens "Get your backup from a trusted friend" on every device (#59; owner request 2026-11-06:
 * outside a restore it adds only what this device lacks); on a device restored from the recovery
 * words it also shows the search's state in a word. Phones show
 * the backup and the trusted friends (#30); the file's export and import need the desktop's save
 * and open dialogs, which the phone builds do not register yet.
 */
export function SettingsAccountBackupGroup({ accountId }: { accountId: string }) {
  const { messages, preference, localeTag } = useI18n();
  const copy = messages.settings.accountBackupWarnings;
  const text = messages.settings;
  const confirm = useConfirm();
  const contacts = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.contacts
      : NO_CONTACTS,
  );
  // #31: the app password is asked only when one is set, in a dialog at the moment an action needs
  // the root signature; without one the system key store unlocks it and nothing is asked.
  const password = useRootPassword(accountId);
  const [busy, setBusy] = useState<"export" | "import" | "backup" | "buddy" | null>(null);
  const status = useStore(backupBuddyStore, state => state.accountId === accountId ? state.status : null);
  const setStatus = (next: AccountBackupStatus | null) => {
    if (backupBuddyStore.getState().accountId === accountId) applyBackupBuddyStatus(accountId, next);
  };
  const [exported, setExported] = useState<AccountExportResult | null>(null);
  const [imported, setImported] = useState<AccountBackupImportResult | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [visibleFriends, setVisibleFriends] = useState(FRIEND_PAGE);
  const generation = useRef(0);
  const restore = useStore(restoreAskStore, (state) => state.accountId === accountId && state.available
    ? searchSummary(state.status) : null);

  useEffect(() => {
    generation.current += 1;
    setVisibleFriends(FRIEND_PAGE);
    setExported(null); setImported(null); setFailure(null); setNotice(null); setBusy(null);
    void refreshBackupBuddies().catch(() => {});
    return () => { generation.current += 1; };
  }, [accountId]);

  /** Runs one action, with the app password when one is set (asked for then; never kept). */
  async function run<T>(kind: "export" | "import" | "backup" | "buddy", action: (secret: string) => Promise<T>, signs = true): Promise<T | null> {
    const own = generation.current;
    const secret = signs ? await password.request() : "";
    if (secret === null || generation.current !== own) return null;
    setBusy(kind); setExported(null); setImported(null); setFailure(null); setNotice(null);
    const next = await action(secret);
    if (generation.current !== own) return null;
    setBusy(null);
    return next;
  }
  async function refreshStatus() { await refreshBackupBuddies().catch(() => {}); }
  async function exportBackup() {
    const next = await run("export", (secret) => exportAccountBackup(accountId, preference, secret, messages.common.fileFilters.backup));
    if (next !== null) { setExported(next); void refreshStatus(); }
  }
  function importBackup(resume: boolean, replacementId?: string) {
    const own = generation.current;
    const current = () => own === generation.current;
    void confirm({
      title: text.accountBackupImportConfirmTitle,
      description: replacementId ? text.accountBackupDiscardSkipped : text.accountBackupImportConfirm,
      confirmLabel: replacementId ? text.accountBackupReplaceSkipped
        : resume ? text.accountBackupFinishImport : text.accountBackupImportConfirmLabel,
      ...(replacementId ? { tone: "danger" as const } : {}),
    }).then(async (answer) => {
      if (answer.status !== "confirmed" || !current()) return;
      const next = await run("import", (secret) =>
        resume ? resumeAccountBackupImport(accountId, secret, replacementId, current)
          : importAccountBackup(accountId, secret, messages.common.fileFilters.backup, current));
      if (next !== null) { setImported(next); void refreshStatus(); }
    });
  }
  function discardHistory(partial: Extract<AccountBackupImportResult, { kind: "incomplete" }>) {
    const own = generation.current;
    void confirm({
      title: text.accountBackupDiscardHistory,
      description: text.accountBackupDiscardHistoryWarning,
      confirmLabel: text.accountBackupDiscardHistory,
      tone: "danger",
    }).then(async (answer) => {
      if (answer.status !== "confirmed" || own !== generation.current) return;
      const next = await run("import", () => discardIncompleteHistory(accountId, partial), false);
      if (next !== null) { setImported(next); void refreshStatus(); }
    });
  }
  async function backUpNow() {
    const next = await run("backup", (secret) => settled(backUpToBuddies(accountId, preference, secret)));
    if (next === null) return;
    if (next.ok) { setStatus(next.value); } else setFailure(text.accountBackupFailed(next.code));
  }

  async function setEnabled(enabled: boolean) {
    const next = await run("buddy", () => settled(setBackupFriendsEnabled(enabled)), false);
    if (next === null) return;
    if (next.ok) { setStatus(next.value); } else {
      setFailure(text.accountBackupBuddyFailed(next.code));
      void refreshStatus();
    }
  }
  function toggleFriendBackups(on: boolean) {
    if (on) { void setEnabled(true); return; }
    const own = generation.current;
    void confirm({
      title: text.accountBackupFriendsOffTitle,
      description: text.accountBackupFriendsOffDescription,
      confirmLabel: text.accountBackupFriendsOffConfirm,
      tone: "danger",
    }).then(async (answer) => {
      if (answer.status !== "confirmed" || generation.current !== own) return;
      const revoked = await run("buddy", () => settled(turnOffFriendBackups(
        accountId, setStatus, password.request, () => generation.current === own,
      )), false);
      if (revoked === null) return;
      void refreshStatus();
      if (!revoked.ok) { setFailure(text.accountBackupBuddyFailed(revoked.code)); return; }
      if (revoked.value === null) return;
      setStatus(revoked.value.status);
      const notice = backupTrustNotice(revoked.value.outcome);
      if (notice !== null) setNotice(messages.backupBuddy[notice]);
    });
  }

  const nowMs = Date.now();
  const friends = contacts.filter((contact) => contact.state === "accepted");
  const friendIds = new Set(friends.map((friend) => friend.accountId));
  const details = backupStatusDetails(status);
  const buddiesById = new Map(details.buddies.map((buddy) => [buddy.accountId, buddy]));
  const others = details.buddies.filter((buddy) => buddy.trusted && !friendIds.has(buddy.accountId));
  const canRetryWithdrawal = status?.enabled === false && details.unsigned > 0;
  const friendBackups = status?.enabled ?? false;
  const describe = (buddy: BackupBuddyStatus | undefined, name: string): string | undefined => {
    if (buddy === undefined) return undefined;
    const parts: string[] = [];
    switch (buddyProtection(buddy)) {
      case "verified": {
        const ago = relativeAgo(nowMs, buddy.verifiedAtMs!, localeTag);
        parts.push(ago === null ? text.accountBackupBuddyVerifiedNow : text.accountBackupBuddyVerified(ago));
        break;
      }
      case "mutual":
        parts.push(text.accountBackupBuddyMutual(name));
        break;
      case "trusted":
        parts.push(text.accountBackupBuddyWaiting(name));
        break;
      case "requested":
        parts.push(text.accountBackupBuddyTrustsYou(name));
        break;
      case "none":
        break;
    }
    if (buddy.holdingBytes !== null) parts.push(text.accountBackupBuddyHolding(formatBytes(buddy.holdingBytes, localeTag, messages.common.units)));
    return parts.length === 0 ? undefined : parts.join(". ");
  };
  const buddySwitch = (peer: string, name: string) => {
    const buddy = buddiesById.get(peer);
    const trusted = buddy?.trusted ?? false;
    return (
      <HubSwitch key={peer} checked={trusted} busy={busy === "buddy"} label={name} description={describe(buddy, name)}
        disabled={status === null || busy !== null}
        onCheckedChange={() => openBackupBuddy(peer, name)} />
    );
  };
  const ownBackup = status?.ownBackup ?? null;
  const lastBackup = ownBackup === null ? null : relativeAgo(nowMs, ownBackup.createdAtMs, localeTag);

  return <>
    <SettingsGroup title={text.accountBackupTitle} description={text.accountBackupWarning}>
      <SettingsRow label={messages.devices.restore.ask.settingsEntry}
        description={restore === null ? undefined : messages.devices.restore.ask.summary[restore]}>
        <HubButton variant="secondary" onClick={openRestoreAsk}>{messages.devices.restore.askFriend}</HubButton>
      </SettingsRow>
      {status !== null && <HubCallout tone="info">
        {ownBackup === null ? text.accountBackupNone : lastBackup === null ? text.accountBackupLast(text.accountBackupJustNow) : text.accountBackupLast(lastBackup)}
      </HubCallout>}
      {friendBackups && status?.waitingForUnlock === true && <SettingsResult tone="warning">{text.accountBackupWaitingUnlock}</SettingsResult>}
      {status?.unverified === true && <SettingsResult tone="warning">{text.accountBackupUnverified}</SettingsResult>}
      <div className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-group-actions">
        {friendBackups && <HubButton onClick={() => void backUpNow()} disabled={busy !== null}>{busy === "backup" ? text.accountBackupBackingUp : text.accountBackupBackUpNow}</HubButton>}
        <HubButton variant="secondary" onClick={() => void exportBackup()} disabled={busy !== null}>{busy === "export" ? text.accountBackupSaving : text.accountBackupExport}</HubButton>
        <HubButton variant="secondary" onClick={() => importBackup(false)} disabled={busy !== null}>{busy === "import" ? text.accountBackupImporting : text.accountBackupImport}</HubButton>
      </div>
      {details.importUnavailable && <SettingsResult tone="warning">{copy.importUnavailable}</SettingsResult>}
      {imported?.kind === "skipped" && <SettingsResult tone="warning">
        {text.accountBackupDiscardSkipped}
        <HubButton variant="secondary" size="sm" disabled={busy !== null}
          onClick={() => importBackup(true, imported.replacementId)}>{text.accountBackupReplaceSkipped}</HubButton>
      </SettingsResult>}
      {imported?.kind === "incomplete" && <SettingsResult tone="warning">
        {text.accountBackupPartialHistory(imported.history.entries, imported.history.imported, imported.history.refused)}
        <HubButton variant="secondary" size="sm" disabled={busy !== null}
          onClick={() => discardHistory(imported)}>{text.accountBackupDiscardHistory}</HubButton>
        {imported.reload && <HubButton variant="secondary" size="sm" onClick={() => window.location.reload()}>{text.accountBackupImportRestart}</HubButton>}
      </SettingsResult>}
      {!details.importUnavailable && status?.importPending === true && <SettingsResult tone="warning">
        {text.accountBackupPendingImport}
        <HubButton variant="secondary" size="sm" onClick={() => importBackup(true)} disabled={busy !== null}>{text.accountBackupFinishImport}</HubButton>
      </SettingsResult>}
      {imported?.kind === "imported" && <SettingsResult tone={imported.waiting > 0 || imported.failed > 0 || imported.left > 0 || imported.older || imported.skipped > 0 ? "warning" : "success"}>
        {text.accountBackupImported(imported.contacts, imported.spaces, imported.blocks, imported.waiting, imported.failed)}
        {imported.left > 0 && <> {text.accountBackupImportLeft}</>}
        {imported.older && <> {text.accountBackupImportOlder}</>}
        {imported.skipped > 0 && <> {text.accountBackupSettingsSkipped}</>}
        {imported.reload && <HubButton variant="secondary" size="sm" onClick={() => window.location.reload()}>{text.accountBackupImportRestart}</HubButton>}
      </SettingsResult>}
      {imported?.kind === "failed" && <SettingsResult tone="error">{text.accountBackupImportFailed(imported.code)}</SettingsResult>}
      {exported !== null && <BackupExportResult result={exported} />}
      {failure !== null && <SettingsResult tone="error">{failure}</SettingsResult>}
      {password.prompt}
    </SettingsGroup>
    <SettingsGroup title={text.accountBackupBuddiesTitle} info={<HubTermTip term="trustedFriend" />}
      description={text.accountBackupBuddiesDescription}>
      {/* The no-guarantee warning leads the backup group above; the switch does not repeat it. */}
      <HubSwitch checked={friendBackups} disabled={status === null || busy !== null} label={text.accountBackupFriendsToggle}
        onCheckedChange={toggleFriendBackups} />
      {details.unavailable && <SettingsResult tone="warning">{text.accountBackupBuddyFailed("backup_status_unavailable")}</SettingsResult>}
      {status?.enabled === false && details.unconfirmed > 0 && <SettingsResult tone="warning">{copy.unconfirmed}</SettingsResult>}
      {canRetryWithdrawal && <SettingsResult tone="warning">{copy.unsigned}</SettingsResult>}
      {canRetryWithdrawal && <HubButton variant="secondary" disabled={busy !== null}
        onClick={() => toggleFriendBackups(false)}>{text.accountBackupFriendsOffConfirm}</HubButton>}
      {notice !== null && <HubCallout tone="info">{notice}</HubCallout>}
      {friendBackups && (friends.length === 0 && others.length === 0
        ? <HubCallout tone="info">{text.accountBackupNoFriends}</HubCallout>
        : <>
          {friends.slice(0, visibleFriends).map((friend) => buddySwitch(friend.accountId, friend.profile?.displayName ?? friend.accountId.slice(0, 12)))}
          {others.slice(0, Math.max(0, visibleFriends - friends.length)).map((buddy) => buddySwitch(buddy.accountId, buddy.accountId.slice(0, 12)))}
          {visibleFriends < friends.length + others.length && <HubButton variant="secondary"
            onClick={() => setVisibleFriends(count => count + FRIEND_PAGE)}>{copy.more}</HubButton>}
        </>)}
      {status !== null && status.heldForOthers > 0 && <HubCallout tone="info">
        {text.accountBackupHeldTotal(status.heldForOthers, formatBytes(status.heldBytes, localeTag, messages.common.units))}
      </HubCallout>}
    </SettingsGroup>
  </>;
}
