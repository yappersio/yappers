// #59 "Get your backup from a trusted friend": the person enters a trusted friend's friend code
// (short or permanent, as Add person takes it) or picks one of their friends, and the app asks that
// friend directly for the backup. While the ask runs, the steps follow the search's `asking` phase
// (connecting, found, restoring); then it says how many friends and Spaces are back, or why it did
// not work, and lets the person try another friend.
//
// Owner request 2026-11-06: outside a restore (on any device), the copy installs nothing here. The
// owner closes this dialog and asks to merge what it would add; a copy that adds nothing says so
// here, with when it was made and who keeps it.

import { useId, useState } from "react";

import type { BackupMergeReview, ContactSnapshot, RestoreAskOutcome, RestoreBackupSearch } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubListRow } from "../../shared/ui/primitive/HubListRow";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { HubStepper, type HubStepperStep } from "../../shared/ui/primitive/HubStepper";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { friendName } from "../people/personName";
import { keepShortCodeCaret } from "../shortCodes/keepShortCodeCaret";
import { formatShortCodeInput } from "../shortCodes/shortCode";

import { BackupMergeFacts } from "./BackupMergeFacts";
import { askCode, askPhase } from "./restoreModel";

export type AskTarget = { code: string } | { accountId: string; name: string };

/** What the ask ended with: an outcome, a command failure's code, or a copy that adds nothing here. */
export type AskResult = { outcome: RestoreAskOutcome } | { errorCode: string } | { nothing: BackupMergeReview };

type View =
  | { kind: "form"; reason: string | null }
  | { kind: "asking"; name: string | null }
  | { kind: "unlock" }
  | { kind: "installed" }
  | { kind: "nothing"; review: BackupMergeReview };

export function AskFriendDialog({ status, friends, onAsk, onUnlock, onDone, onClose }: {
  /** The search's latest state: `asking` while the ask runs, `installed` once it is back. */
  status: RestoreBackupSearch | null;
  friends: readonly ContactSnapshot[];
  onAsk(target: AskTarget): Promise<AskResult>;
  /** Restores a found copy the root could not open alone; resolves with the search after it. */
  onUnlock(): Promise<RestoreBackupSearch | null>;
  /** The copy is back: the person goes on. */
  onDone(): void;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.devices.restore;
  const ask = text.ask;
  const formId = useId();
  const [code, setCode] = useState("");
  const [view, setView] = useState<View>({ kind: "form", reason: null });
  const [unlocking, setUnlocking] = useState(false);

  async function run(target: AskTarget) {
    setView({ kind: "asking", name: "name" in target ? target.name : null });
    const result = await onAsk(target);
    if ("errorCode" in result) {
      setView({ kind: "form", reason: messages.devices.error(result.errorCode) });
      return;
    }
    if ("nothing" in result) {
      setView({ kind: "nothing", review: result.nothing });
      return;
    }
    if (result.outcome === "installed") setView({ kind: "installed" });
    else if (result.outcome === "needs_unlock") setView({ kind: "unlock" });
    // An older copy than one this device knows: the restore step shows what it holds (#64).
    else if (result.outcome === "needs_confirm") onClose();
    // The owner closed this dialog and asks to merge the copy.
    else if (result.outcome === "review") return;
    else setView({ kind: "form", reason: ask.reason[result.outcome] ?? null });
  }

  function submit() {
    const target = askCode(code);
    if (target === null) {
      setView({ kind: "form", reason: ask.reason.invalid_code ?? null });
      return;
    }
    void run({ code: target });
  }

  async function unlock() {
    setUnlocking(true);
    const next = await onUnlock();
    setUnlocking(false);
    if (next?.kind === "installed") setView({ kind: "installed" });
  }

  const installed = status?.kind === "installed" ? status : null;
  const holder = status?.kind === "asking" ? status.holderName?.trim() || null : null;
  const name = view.kind === "asking" ? holder ?? view.name : null;
  const phase = askPhase(status);
  const steps: HubStepperStep[] = [
    { id: "connecting", label: ask.stepConnect, status: phase === "connecting" ? "current" : "done" },
    { id: "found", label: ask.stepFound, status: phase === "found" ? "current" : phase === "restoring" ? "done" : "upcoming" },
    { id: "restoring", label: ask.stepRestore, status: phase === "restoring" ? "current" : "upcoming" },
  ];

  const footer = view.kind === "installed"
    ? <HubButton variant="primary" onClick={onDone}>{text.continue}</HubButton>
    : view.kind === "nothing"
      ? <>
        <HubButton variant="secondary" onClick={() => setView({ kind: "form", reason: null })}>{text.askFriend}</HubButton>
        <HubButton variant="primary" onClick={onClose}>{messages.common.close}</HubButton>
      </>
      : view.kind === "unlock"
      ? <>
        <HubButton variant="secondary" disabled={unlocking} onClick={() => setView({ kind: "form", reason: null })}>{text.askFriend}</HubButton>
        <HubButton variant="primary" busy={unlocking} disabled={unlocking} onClick={() => void unlock()}>{text.restore}</HubButton>
      </>
      : view.kind === "asking"
        ? <HubButton variant="secondary" onClick={onClose}>{messages.common.close}</HubButton>
        : <>
          <HubButton variant="secondary" onClick={onClose}>{text.notNow}</HubButton>
          <HubButton variant="primary" type="submit" form={formId} disabled={code.trim() === ""}>{ask.send}</HubButton>
        </>;

  return (
    <HubDialog open onClose={view.kind === "installed" ? onDone : onClose} size="md" title={ask.title}
      description={view.kind === "form" ? ask.lead : undefined} closeLabel={messages.common.close}
      busy={view.kind === "asking"} contentProps={{ "data-restore-ask": view.kind }} footer={footer}
      feedback={view.kind === "form" && view.reason !== null
        ? <p data-scope="dialog" data-part="feedback-notice" data-tone="danger" role="alert"
          className="hub-has-scope hub-scope-dialog hub-has-part hub-part-feedback-notice">{view.reason}</p>
        : null}>
      {view.kind === "form" && <>
        <form id={formId} data-scope="restore-ask" data-part="form" className="hub-has-scope hub-scope-restore-ask hub-has-part hub-part-form"
          onSubmit={(event) => { event.preventDefault(); submit(); }}>
          <HubField label={ask.codeLabel}>
            <HubTextField data-hub-initial-focus data-short-code-input="" value={code} autoComplete="off" autoCapitalize="characters"
              spellCheck={false} maxLength={2_749}
              onChange={(event) => {
                setCode(formatShortCodeInput(event.target.value));
                keepShortCodeCaret(event.target);
                // A reason belongs to the friend it was about; editing the code drops it.
                setView({ kind: "form", reason: null });
              }} />
          </HubField>
        </form>
        {friends.length > 0 && <section data-scope="restore-ask" data-part="friends" aria-label={ask.friendsLabel}
          className="hub-has-scope hub-scope-restore-ask hub-has-part hub-part-friends">
          <h3 data-scope="restore-ask" data-part="label" data-type="section-label"
            className="hub-has-scope hub-scope-restore-ask hub-has-part hub-part-label">{ask.friendsLabel}</h3>
          <ul data-scope="restore-ask" data-part="list" className="hub-has-scope hub-scope-restore-ask hub-has-part hub-part-list">
            {friends.map((friend) => {
              const shown = friendName(friend, messages);
              return (
                <HubListRow key={friend.accountId} as="li"
                  icon={<HubAvatar seed={friend.accountId} name={shown} size="sm" standalone={false} />}
                  label={<span dir="auto" data-user-text="">{shown}</span>}
                  end={<HubButton size="sm" variant="secondary" onClick={() => void run({ accountId: friend.accountId, name: shown })}>{ask.send}</HubButton>} />
              );
            })}
          </ul>
        </section>}
      </>}
      {view.kind !== "form" && (
        <div data-scope="restore-step" data-part="body" data-status={view.kind}
          className="hub-has-scope hub-scope-restore-step hub-has-part hub-part-body">
          {view.kind === "asking" && <HubStepper steps={steps} />}
          {view.kind === "asking" && <HubSpinner size={24} />}
          <h3 data-scope="restore-step" data-part="heading" role="status"
            className="hub-has-scope hub-scope-restore-step hub-has-part hub-part-heading">
            {view.kind === "installed" ? text.installed : view.kind === "unlock" ? text.needsUnlock
              : view.kind === "nothing" ? ask.merge.nothingTitle
                : phase === "connecting" ? ask.connecting(name) : phase === "found" ? ask.found(name) : ask.restoring}
          </h3>
          {view.kind === "installed" && installed !== null && (
            <p data-scope="restore-step" data-part="detail" className="hub-has-scope hub-scope-restore-step hub-has-part hub-part-detail">
              {ask.back(installed.contacts, installed.spaces)}
            </p>
          )}
          {view.kind === "nothing" && (
            <p data-scope="restore-step" data-part="detail" className="hub-has-scope hub-scope-restore-step hub-has-part hub-part-detail">
              {ask.merge.nothingDetail}
            </p>
          )}
        </div>
      )}
      {view.kind === "nothing" && <BackupMergeFacts review={view.review} summary={null} />}
    </HubDialog>
  );
}
