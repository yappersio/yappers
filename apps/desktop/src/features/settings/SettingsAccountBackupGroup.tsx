import { useEffect, useRef, useState } from "react";
import type { ContactSnapshot } from "../../bridge/backend";
import { commandErrorCode } from "../../bridge/backend";
import { formatBytes } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { lastSeenAgo } from "../../shared/presence/personPresence";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { useAppLockStore } from "../lock/appLockStore";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubSecretField } from "../../shared/ui/primitive/HubSecretField";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { isAndroidRuntime, isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { SettingsGroup, SettingsResult } from "./SettingsPage";
import {
  backUpToBuddies, exportAccountBackup, importAccountBackup, loadAccountBackupStatus, resumeAccountBackupImport, setBackupBuddies,
  setBackupFriendsEnabled,
  type AccountBackupImportResult, type AccountBackupStatus, type AccountExportResult, type BackupBuddyStatus,
} from "./accountStateExport";

const NO_CONTACTS: readonly ContactSnapshot[] = [];

function relativeAgo(nowMs: number, atMs: number, localeTag: string): string | null {
  const ago = lastSeenAgo(nowMs, atMs);
  if (ago === "now") return null;
  return new Intl.RelativeTimeFormat(localeTag, { numeric: "auto", style: "long" }).format(-ago.value, ago.unit);
}

type Outcome<T> = { ok: true; value: T } | { ok: false; code: string };

function settled<T>(promise: Promise<T>): Promise<Outcome<T>> {
  return promise.then((value) => ({ ok: true as const, value }), (error: unknown) => ({ ok: false as const, code: commandErrorCode(error) }));
}

/**
 * The account backup (P-ACCOUNT-BACKUP): the no-guarantee warning, the unlock password a root
 * signature needs, a fresh backup for the trusted friends, the export file and its import, and
 * the backup buddies -- accepted friends this account trusts with an encrypted copy. Phones show
 * the backup and the trusted friends (#30); the file's export and import need the desktop's save
 * and open dialogs, which the phone builds do not register yet.
 */
export function SettingsAccountBackupGroup({ accountId }: { accountId: string }) {
  const { messages, preference, localeTag } = useI18n();
  const text = messages.settings;
  const confirm = useConfirm();
  const contacts = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.contacts
      : NO_CONTACTS,
  );
  // #31: the app password is asked only when one is set, in a dialog at the moment an action needs
  // the root signature; without one the system key store unlocks it and nothing is asked.
  const passwordSet = useAppLockStore((state) => state.status?.passwordSet === true);
  const [ask, setAsk] = useState<{ resolve(secret: string | null): void } | null>(null);
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState<"export" | "import" | "backup" | "buddy" | null>(null);
  const [status, setStatus] = useState<AccountBackupStatus | null>(null);
  const [exported, setExported] = useState<AccountExportResult | null>(null);
  const [imported, setImported] = useState<AccountBackupImportResult | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const generation = useRef(0);
  const mobile = isMobileRuntime();

  useEffect(() => {
    generation.current += 1;
    const own = generation.current;
    setExported(null); setImported(null); setFailure(null); setBusy(null); setStatus(null);
    loadAccountBackupStatus().then((next) => { if (generation.current === own) setStatus(next); }, () => {});
    return () => { generation.current += 1; };
  }, [accountId]);

  function askPassword(): Promise<string | null> {
    return new Promise((resolve) => { setTyped(""); setAsk({ resolve }); });
  }
  function answer(secret: string | null) {
    ask?.resolve(secret); setAsk(null); setTyped("");
  }
  /** Runs one action, with the app password when one is set (asked for then; never kept). */
  async function run<T>(kind: "export" | "import" | "backup" | "buddy", action: (secret: string) => Promise<T>, signs = true): Promise<T | null> {
    const own = generation.current;
    const secret = passwordSet && signs ? await askPassword() : "";
    if (secret === null || generation.current !== own) return null;
    setBusy(kind); setExported(null); setImported(null); setFailure(null);
    const next = await action(secret);
    if (generation.current !== own) return null;
    setBusy(null);
    return next;
  }
  async function refreshStatus() {
    const own = generation.current;
    const next = await loadAccountBackupStatus().catch(() => null);
    if (next !== null && generation.current === own) setStatus(next);
  }
  async function exportBackup() {
    const next = await run("export", (secret) => exportAccountBackup(accountId, preference, secret));
    if (next !== null) { setExported(next); void refreshStatus(); }
  }
  function importBackup(resume: boolean) {
    void confirm({
      title: text.accountBackupImportConfirmTitle,
      description: text.accountBackupImportConfirm,
      confirmLabel: resume ? text.accountBackupFinishImport : text.accountBackupImportConfirmLabel,
    }).then(async (answer) => {
      if (answer.status !== "confirmed") return;
      const next = await run("import", (secret) =>
        resume ? resumeAccountBackupImport(accountId, secret) : importAccountBackup(accountId, secret));
      if (next !== null) { setImported(next); void refreshStatus(); }
    });
  }
  async function backUpNow() {
    const next = await run("backup", (secret) => settled(backUpToBuddies(accountId, preference, secret)));
    if (next === null) return;
    if (next.ok) setStatus(next.value); else setFailure(text.accountBackupFailed(next.code));
  }
  async function changeBuddies(peers: string[], trusted: boolean) {
    const next = await run("buddy", (secret) => settled(setBackupBuddies(accountId, peers, trusted, secret)));
    if (next === null) return;
    if (next.ok) setStatus(next.value); else setFailure(text.accountBackupBuddyFailed(next.code));
  }
  function toggleBuddy(peer: string, name: string, trusted: boolean) {
    if (trusted) { void changeBuddies([peer], true); return; }
    // Stopping drops the copy kept for the friend: it asks first.
    void confirm({
      title: text.accountBackupStopTitle(name),
      description: text.accountBackupStopDescription,
      confirmLabel: text.accountBackupStopConfirm,
      tone: "danger",
    }).then((answer) => { if (answer.status === "confirmed") void changeBuddies([peer], false); });
  }
  async function setEnabled(enabled: boolean) {
    const next = await run("buddy", () => settled(setBackupFriendsEnabled(enabled)), false);
    if (next === null) return;
    if (next.ok) setStatus(next.value); else setFailure(text.accountBackupBuddyFailed(next.code));
  }
  function toggleFriendBackups(on: boolean) {
    if (on) { void setEnabled(true); return; }
    const trusted = (status?.buddies ?? []).filter((buddy) => buddy.trusted).map((buddy) => buddy.accountId);
    if (trusted.length === 0) { void setEnabled(false); return; }
    // Turning off stops every buddy: each drops the other's copy, so it asks first.
    void confirm({
      title: text.accountBackupFriendsOffTitle,
      description: text.accountBackupFriendsOffDescription,
      confirmLabel: text.accountBackupFriendsOffConfirm,
      tone: "danger",
    }).then(async (answer) => {
      if (answer.status !== "confirmed") return;
      const revoked = await run("buddy", (secret) => settled(setBackupBuddies(accountId, trusted, false, secret)));
      if (revoked === null) return;
      if (!revoked.ok) { setFailure(text.accountBackupBuddyFailed(revoked.code)); return; }
      void setEnabled(false);
    });
  }

  const nowMs = Date.now();
  const friends = contacts.filter((contact) => contact.state === "accepted");
  // A friend trusted earlier but no longer a contact still shows, so trust can be withdrawn.
  const others = (status?.buddies ?? []).filter((buddy) => buddy.trusted && !friends.some((friend) => friend.accountId === buddy.accountId));
  const friendBackups = status?.enabled ?? false;
  const describe = (buddy: BackupBuddyStatus | undefined): string | undefined => {
    if (buddy === undefined) return undefined;
    const parts: string[] = [];
    if (buddy.trusted && buddy.trustsBack) {
      const ago = buddy.verifiedAtMs === null ? undefined : relativeAgo(nowMs, buddy.verifiedAtMs, localeTag);
      parts.push(ago === undefined ? text.accountBackupBuddyMutual : ago === null ? text.accountBackupBuddyVerifiedNow : text.accountBackupBuddyVerified(ago));
    } else if (buddy.trusted) parts.push(text.accountBackupBuddyWaiting);
    else if (buddy.trustsBack) parts.push(text.accountBackupBuddyTrustsYou);
    if (buddy.holdingBytes !== null) parts.push(text.accountBackupBuddyHolding(formatBytes(buddy.holdingBytes, localeTag, messages.common.units)));
    return parts.length === 0 ? undefined : parts.join(". ");
  };
  const buddySwitch = (peer: string, name: string) => {
    const buddy = status?.buddies.find((entry) => entry.accountId === peer);
    const trusted = buddy?.trusted ?? false;
    return (
      <HubSwitch key={peer} checked={trusted} busy={busy === "buddy"} label={name} description={describe(buddy)}
        disabled={status === null || busy !== null}
        onCheckedChange={(next) => toggleBuddy(peer, name, next)} />
    );
  };
  const ownBackup = status?.ownBackup ?? null;
  const lastBackup = ownBackup === null ? null : relativeAgo(nowMs, ownBackup.createdAtMs, localeTag);

  return <>
    <SettingsGroup title={text.accountBackupTitle} description={text.accountBackupWarning}>
      {status !== null && <p data-scope="settings-page" data-part="note" data-type="caption"
        className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-note">
        {ownBackup === null ? text.accountBackupNone : lastBackup === null ? text.accountBackupLast(text.accountBackupJustNow) : text.accountBackupLast(lastBackup)}
      </p>}
      {status?.waitingForUnlock === true && <SettingsResult tone="warning">{text.accountBackupWaitingUnlock}</SettingsResult>}
      {status?.unverified === true && <SettingsResult tone="warning">{text.accountBackupUnverified}</SettingsResult>}
      {friendBackups && <HubButton onClick={() => void backUpNow()} disabled={busy !== null}>{busy === "backup" ? text.accountBackupBackingUp : text.accountBackupBackUpNow}</HubButton>}
      {(!mobile || isAndroidRuntime()) && <>
        <HubButton variant="secondary" onClick={() => void exportBackup()} disabled={busy !== null}>{busy === "export" ? text.accountBackupSaving : text.accountBackupExport}</HubButton>
        <HubButton variant="secondary" onClick={() => importBackup(false)} disabled={busy !== null}>{busy === "import" ? text.accountBackupImporting : text.accountBackupImport}</HubButton>
      </>}
      {status?.importPending === true && <SettingsResult tone="warning">
        {text.accountBackupPendingImport}
        <HubButton variant="secondary" size="sm" onClick={() => importBackup(true)} disabled={busy !== null}>{text.accountBackupFinishImport}</HubButton>
      </SettingsResult>}
      {imported?.kind === "imported" && <SettingsResult tone={imported.left > 0 || imported.older ? "warning" : "success"}>
        {text.accountBackupImported(imported.contacts, imported.spaces, imported.blocks)}
        {imported.left > 0 && <> {text.accountBackupImportLeft}</>}
        {imported.older && <> {text.accountBackupImportOlder}</>}
        {imported.reload && <HubButton variant="secondary" size="sm" onClick={() => window.location.reload()}>{text.accountBackupImportRestart}</HubButton>}
      </SettingsResult>}
      {imported?.kind === "failed" && <SettingsResult tone="error">{text.accountBackupImportFailed(imported.code)}</SettingsResult>}
      {exported?.kind === "saved" && <SettingsResult tone={exported.durable ? "success" : "warning"}>
        {exported.durable ? text.accountBackupSaved(exported.destination) : text.accountBackupDurabilityUnconfirmed(exported.destination)}
      </SettingsResult>}
      {exported?.kind === "failed" && <SettingsResult tone="error">{text.accountBackupFailed(exported.code)}</SettingsResult>}
      {failure !== null && <SettingsResult tone="error">{failure}</SettingsResult>}
      <HubDialog open={ask !== null} onClose={() => answer(null)} size="sm" title={text.accountBackupPasswordTitle}
        description={text.accountBackupPasswordReason} closeLabel={messages.common.close}
        footer={<>
          <HubButton variant="secondary" onClick={() => answer(null)}>{messages.common.cancel}</HubButton>
          <HubButton variant="primary" disabled={typed === ""} onClick={() => answer(typed)}>{text.accountBackupPasswordContinue}</HubButton>
        </>}
      >
        <form onSubmit={(event) => { event.preventDefault(); if (typed !== "") answer(typed); }}>
          <HubField label={text.accountBackupPassword}>
            <HubSecretField value={typed} onChange={(event) => setTyped(event.target.value)} autoComplete="current-password"
              maxLength={1024} autoFocus revealLabel={text.accountBackupRevealPassword} />
          </HubField>
        </form>
      </HubDialog>
    </SettingsGroup>
    <SettingsGroup title={text.accountBackupBuddiesTitle} description={text.accountBackupBuddiesDescription}>
      {/* The no-guarantee warning leads the backup group above; the switch does not repeat it. */}
      <HubSwitch checked={friendBackups} disabled={status === null || busy !== null} label={text.accountBackupFriendsToggle}
        onCheckedChange={toggleFriendBackups} />
      {friendBackups && (friends.length === 0 && others.length === 0
        ? <p data-scope="settings-page" data-part="note" data-type="caption"
          className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-note">{text.accountBackupNoFriends}</p>
        : <>
          {friends.map((friend) => buddySwitch(friend.accountId, friend.profile?.displayName ?? friend.accountId.slice(0, 12)))}
          {others.map((buddy) => buddySwitch(buddy.accountId, buddy.accountId.slice(0, 12)))}
        </>)}
      {status !== null && status.heldForOthers > 0 && <p data-scope="settings-page" data-part="note" data-type="caption"
        className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-note">
        {text.accountBackupHeldTotal(status.heldForOthers, formatBytes(status.heldBytes, localeTag, messages.common.units))}
      </p>}
    </SettingsGroup>
  </>;
}
