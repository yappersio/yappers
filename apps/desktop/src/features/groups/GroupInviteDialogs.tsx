import { Check, Copy } from "lucide-react";
import { useEffect, useState } from "react";

import type { ContactSnapshot } from "../../bridge/backend";
import { commandErrorCode } from "../../bridge/commandErrors";
import {
  approveGroupJoin, approveGroupRequest, createGroupLink, denyGroupJoin, denyGroupRequest,
  groupLinks, groupLinkText, revokeGroupLink, type GroupApproval, type GroupInfo,
} from "../../bridge/groupsBridge";
import type { ScopedJoinLinkSummary } from "../../bridge/scopedJoinBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubSelect } from "../../shared/ui/overlay/HubSelect";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { AccountIdentity } from "../../shared/ui/identity/AccountIdentity";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubNumberField } from "../../shared/ui/primitive/HubNumberField";
import { HubSearchField } from "../../shared/ui/primitive/HubSearchField";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { inviteCandidates, personNameOf, searchCandidates } from "../scopedSpaces/inviteCandidates";
import { JoinLinkCodeField, joinLinkShareText } from "../scopedSpaces/JoinLinkCodeField";
import { sendGroupInvite, deliverApprovedInvite, type GroupInviteOutcome } from "./groupInvites";
import { useGroupsCopy } from "./groupsCopy";
import { useGroupLabel } from "./groupMembers";

/** From this many friends on, a search sits above the picker. */
const SEARCH_FROM = 8;
/** A friend's progress in the picker: being sent, sent, held for approval, or failed. */
type InviteProgress = "sending" | GroupInviteOutcome | "failed";

async function copyGroupLink(text: string) {
  await navigator.clipboard.writeText(text);
}

/**
 * "Add members" (test 0.0.1 #74): the friends who are not in the group, ticked one or many, and one
 * Invite that sends each ticked friend their own invite as a direct message at once -- a spinner
 * on the row, then "Sent". No options, no link to copy.
 */
export function GroupFriendPicker({ info, contacts, memberIds, invited, isCurrent, onSent, onClose }: {
  info: GroupInfo;
  contacts: readonly ContactSnapshot[];
  memberIds: ReadonlySet<string>;
  invited: ReadonlyMap<string, "invited" | "pending">;
  isCurrent(): boolean;
  onSent(): void;
  onClose(): void;
}) {
  const copy = useGroupsCopy(), { localeTag } = useI18n();
  const [chosen, setChosen] = useState<readonly string[]>([]), [query, setQuery] = useState("");
  const [progress, setProgress] = useState<Readonly<Record<string, InviteProgress>>>({});
  const people = inviteCandidates(contacts, memberIds);
  const shown = people.length >= SEARCH_FROM ? searchCandidates(people, query) : people;
  const sending = Object.values(progress).includes("sending");
  const toggle = (id: string) => setChosen(ids => ids.includes(id) ? ids.filter(other => other !== id)
    : [...ids, id]);
  async function inviteOne(accountId: string) {
    setProgress(held => ({ ...held, [accountId]: "sending" }));
    let outcome: InviteProgress;
    try { outcome = await sendGroupInvite(info.groupId, accountId); }
    catch (failure) {
      outcome = "failed";
      if (commandErrorCode(failure) === "scoped_space_full" && isCurrent()) {
        toast.show({ tone: "warning", title: copy.full });
      }
    }
    if (isCurrent()) setProgress(held => ({ ...held, [accountId]: outcome }));
  }
  async function inviteChosen() {
    const targets = chosen;
    setChosen([]);
    await Promise.all(targets.map(inviteOne));
    if (isCurrent()) onSent();
  }
  return <HubDialog open onClose={onClose} title={copy.addMembers} closeLabel={copy.close} size="md"
    dismissLocked={sending} contentProps={{ "data-mobile-page": "" }}
    footer={<HubButton variant="primary" disabled={chosen.length === 0 || sending}
      onClick={() => void inviteChosen()}>
      {chosen.length > 0 ? copy.inviteChosen(new Intl.NumberFormat(localeTag).format(chosen.length))
        : copy.invite}
    </HubButton>}>
    <div className="group-create-people">
      {people.length >= SEARCH_FROM && <HubSearchField label={copy.searchPeople}
        placeholder={copy.searchPeople} clearLabel={copy.close} value={query} onValueChange={setQuery} />}
      {people.length === 0 ? <p className="group-section-empty">{copy.everyoneHere}</p>
        : <div className="group-contact-picker" role="group" aria-label={copy.selectPeople}>
          {shown.map(person => {
            const state = progress[person.accountId], checked = chosen.includes(person.accountId);
            const done = state === "sent" || state === "pending";
            const note = state === undefined ? invited.get(person.accountId) : undefined;
            return <button key={person.accountId} type="button" role="checkbox" aria-checked={checked}
              className="group-person-row" disabled={sending || done}
              onClick={() => toggle(person.accountId)}>
              <HubAvatar seed={person.accountId} name={person.name} size="md" standalone={false} />
              <span className="group-person-name">
                <span data-user-text="" dir="auto">{person.label}</span>
                {note !== undefined && <small>{note === "invited" ? copy.invited : copy.pending}</small>}
              </span>
              {state === "sending" ? <HubSpinner size={16} label={copy.sending} />
                : state === "sent" ? <span className="group-person-state" data-done="">
                  {copy.sent}<Check size={14} aria-hidden="true" /></span>
                : state === "pending" ? <span className="group-person-state">{copy.pending}</span>
                : state === "failed" ? <span className="group-person-state" data-failed="">
                  {copy.failedInvite}</span>
                : <span className="group-person-check" data-checked={checked || undefined}
                  aria-hidden="true">{checked && <Check size={14} />}</span>}
            </button>;
          })}
        </div>}
    </div>
  </HubDialog>;
}

const DAY_MS = 24 * 60 * 60 * 1000;

/**
 * "Create invite link" (test 0.0.1 #74): a small form -- how long the link lasts, how many may use
 * it, and whether each join waits for approval -- then the made link, ready to copy. This
 * account's earlier links sit under the form, only when there are any.
 */
export function GroupLinkDialog({ info, admin, isCurrent, onClose }: {
  info: GroupInfo;
  admin: boolean;
  isCurrent(): boolean;
  onClose(): void;
}) {
  const copy = useGroupsCopy(), { localeTag, messages } = useI18n(), confirm = useConfirm(), label = useGroupLabel();
  const [expiry, setExpiry] = useState("7"), [limit, setLimit] = useState(0);
  const [approval, setApproval] = useState(false), [busy, setBusy] = useState(false);
  const [made, setMade] = useState<{ text: string | null; linkOperationId: string } | null>(null);
  const [links, setLinks] = useState<readonly ScopedJoinLinkSummary[]>([]);
  const [error, setError] = useState<string | null>(null);
  const readLinks = async () => {
    const result = await groupLinks(info.groupId);
    if (isCurrent()) setLinks(result.links.filter(link => link.admits));
  };
  useEffect(() => { void readLinks().catch(() => undefined); }, [info.groupId, info.revision]);
  async function create() {
    setBusy(true); setError(null);
    try {
      const link = await createGroupLink(info.groupId,
        expiry === "none" ? null : Number(expiry) * DAY_MS, limit === 0 ? null : limit, approval);
      if (isCurrent()) {
        setMade({ text: link.pendingApproval ? null : link.linkText, linkOperationId: link.linkOperationId });
      }
    } catch (failure) {
      if (isCurrent()) setError(commandErrorCode(failure) === "scoped_space_full" ? copy.full : copy.failed);
    } finally { if (isCurrent()) setBusy(false); }
  }
  async function copyLink(link: ScopedJoinLinkSummary) {
    try {
      const text = await joinLinkShareText(info.groupId, link.linkOperationId,
        async () => (await groupLinkText(info.groupId, link.linkOperationId)).linkText);
      if (text === null) throw new Error("no link");
      await copyGroupLink(text);
      toast.show({ tone: "positive", title: copy.copied });
    } catch { if (isCurrent()) setError(copy.failed); }
  }
  async function revoke(link: ScopedJoinLinkSummary) {
    const result = await confirm({ title: copy.revokeAsk, description: label(info), confirmLabel: copy.revoke,
      cancelLabel: copy.cancel, tone: "danger",
      target: { key: `${info.groupId}:${link.linkOperationId}`, isCurrent },
      action: async () => {
        try { await revokeGroupLink(info.groupId, link.linkOperationId); return { ok: true }; }
        catch { return { ok: false, message: copy.failed }; }
      } });
    if (result.status === "confirmed" && isCurrent()) void readLinks().catch(() => undefined);
  }
  const number = new Intl.NumberFormat(localeTag);
  const when = new Intl.DateTimeFormat(localeTag, { dateStyle: "medium" });
  return <HubDialog open onClose={onClose} title={copy.inviteLink} closeLabel={copy.close} size="sm"
    dismissLocked={busy} feedback={error ? <p role="alert">{error}</p> : null}
    footer={made ? <HubButton variant="primary" onClick={onClose}>{copy.done}</HubButton>
      : <HubButton variant="primary" disabled={busy} state={busy ? "busy" : "idle"}
        onClick={() => void create()}>{copy.createLink}</HubButton>}>
    {made ? made.text === null ? <p className="group-section-empty">{copy.pending}</p>
      : <JoinLinkCodeField spaceId={info.groupId} linkOperationId={made.linkOperationId} linkText={made.text}
        label={copy.linkCreated} copyLabel={copy.copyInvite} copiedLabel={copy.copied} failedLabel={copy.failed} />
      : <div className="group-form">
        <HubSelect label={copy.expiry} value={expiry} onValueChange={setExpiry} placeholder={copy.expiry}
          options={[{ value: "1", label: copy.oneDay }, { value: "7", label: copy.sevenDays },
            { value: "30", label: copy.thirtyDays }, { value: "none", label: copy.never }]} />
        <HubField label={copy.useLimit}>
          <HubNumberField value={limit} min={0} max={65535}
            format={value => value === 0 ? copy.unlimited : number.format(value)} onCommit={setLimit}
            decrementLabel={messages.ui.numberField.decrement}
            incrementLabel={messages.ui.numberField.increment} />
        </HubField>
        <HubSwitch label={copy.linkApproval} checked={approval} onCheckedChange={setApproval} />
        {links.length > 0 && <section className="group-link-list" aria-label={copy.activeLinks}>
          <h3 data-type="section-label">{copy.activeLinks}</h3>
          <ul>{links.map(link => <li key={link.linkOperationId}>
            <span>
              <span>{copy.uses}: {number.format(link.uses)} / {link.maxUses === null ? copy.unlimited
                : number.format(link.maxUses)}</span>
              <small>{link.expiresAtMs === null ? copy.never : when.format(link.expiresAtMs)}</small>
            </span>
            {link.own && <HubButton size="sm" variant="ghost" icon={<Copy size={16} aria-hidden="true" />}
              onClick={() => void copyLink(link)}>{copy.copy}</HubButton>}
            {admin && <HubButton size="sm" variant="ghost" onClick={() => void revoke(link)}>
              {copy.revoke}</HubButton>}
          </li>)}</ul>
        </section>}
      </div>}
  </HubDialog>;
}

/**
 * The join requests an admin decides on (test 0.0.1 #74), shown from the info dialog only while
 * there are any. An approved invite request goes to its friend as a direct message at once.
 */
export function GroupRequestsDialog({ info, requests, contacts, isCurrent, onDone, onClose }: {
  info: GroupInfo;
  requests: readonly GroupApproval[];
  contacts: readonly ContactSnapshot[];
  isCurrent(): boolean;
  onDone(): void;
  onClose(): void;
}) {
  const copy = useGroupsCopy();
  const [busy, setBusy] = useState(false), [error, setError] = useState<string | null>(null);
  const [links, setLinks] = useState<Record<string, { account: string; text: string }>>({});

  async function decide(request: GroupApproval, approve: boolean) {
    setBusy(true); setError(null);
    try {
      if (request.kind === "join" && request.target !== null) {
        await (approve ? approveGroupJoin : denyGroupJoin)(info.groupId, request.target);
      } else if (!approve) {
        await denyGroupRequest(info.groupId, request.operationId);
      } else {
        const result = await approveGroupRequest(info.groupId, request.operationId,
          request.kind === "invite" ? "invite" : "link");
        if (request.kind === "invite" && request.target !== null && result.linkText !== null) {
          const link = await deliverApprovedInvite(request.target, result.linkText);
          if (isCurrent() && link !== null) {
            setLinks(previous => ({ ...previous, [request.operationId]: link }));
          }
        }
      }
      if (isCurrent()) onDone();
    } catch { if (isCurrent()) setError(copy.failed); }
    finally { if (isCurrent()) setBusy(false); }
  }
  return <HubDialog open onClose={onClose} title={copy.approvals} closeLabel={copy.close} size="md"
    dismissLocked={busy} feedback={error ? <p role="alert">{error}</p> : null}>
    {Object.entries(links).map(([id, link]) => <div key={id} className="group-pass-invite">
      <p>{copy.passInvite(personNameOf(contacts, link.account))}</p>
      <HubButton size="sm" variant="secondary" icon={<Copy size={16} aria-hidden="true" />} onClick={() => void copyGroupLink(link.text)
        .then(() => toast.show({ tone: "positive", title: copy.copied }))
        .catch(() => setError(copy.failed))}>{copy.copy}</HubButton>
    </div>)}
    <ul className="group-request-list">{requests.filter(request => !links[request.operationId]).map(request => {
      const who = request.target ?? request.issuer;
      return <li key={`${request.kind}:${request.operationId}`}>
        <HubAvatar seed={who} name={personNameOf(contacts, who)} size="md" standalone={false} />
        <div className="group-approval-who">
          <span data-user-text="" dir="auto">{personNameOf(contacts, who)}</span>
          {request.target !== null && <AccountIdentity accountId={request.target} spaceId={info.groupId} />}
        </div>
        <HubButton size="sm" variant="primary" disabled={busy}
          onClick={() => void decide(request, true)}>{copy.approve}</HubButton>
        <HubButton size="sm" variant="ghost" disabled={busy}
          onClick={() => void decide(request, false)}>{copy.deny}</HubButton>
      </li>;
    })}</ul>
  </HubDialog>;
}
