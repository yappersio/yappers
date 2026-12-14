import { useEffect, useId, useMemo, useRef, useState, type Ref } from "react";
import { Settings } from "lucide-react";

import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubCopyField } from "../../shared/ui/primitive/HubCopyField";
import { spaceShareLinkFor } from "../shortCodes/shortCode";
import { ScopedJoiningSettings } from "./ScopedJoiningSettings";
import { inviteDialogJoinLinkAction } from "./scopedSpaceSettingsActions";
import { HubTabs } from "../../shared/ui/primitive/HubTabs";

import { InviteFriends } from "./InviteFriends";
import { InviteSendingView, inviteInFlight } from "./InviteSendingView";
import { InvitesSent } from "./InvitesSent";
import { SpaceInviteCode } from "./SpaceInviteCode";
import {
  friendCount,
  inviteCandidates,
  pickerAvailability,
  type InvitePerson,
} from "./inviteCandidates";
import { summarizeInvites, type InviteFlow, type InviteFlowState } from "./inviteFlow";
import { pickerNote } from "./inviteNote";
import {
  useInviteFlow,
  useInviteJoinPolicy,
  useInviteMembers,
  useLocalAccountId,
  type InviteMembers,
  type InvitePolicyState,
} from "./useInviteFlow";

const NO_MEMBERS: ReadonlySet<string> = new Set();

export type InviteTab = "friends" | "link";

/**
 * The dialog's tabs under a join policy (pure): an invite-only Space takes no code, so only its
 * Friends tab shows; while the policy is read, or could not be, both do.
 */
export function inviteTabs(policy: InvitePolicyState): readonly InviteTab[] {
  return policy.phase === "ready" && policy.policy === "invite_only" ? ["friends"] : ["friends", "link"];
}

/**
 * What the frame is doing, for the looks' morph: the picker, the sending view, or the picker again
 * after a run.
 */
export function inviteFlowAttribute(state: Pick<InviteFlowState, "phase" | "finished">): string {
  if (state.phase === "sending") return "sending";
  return state.finished ? "returned" : "compose";
}

/** Two texts in one place, the one that fits the view showing and the other faded out (the header). */
function StackedText({
  phase,
  compose,
  sending,
}: {
  phase: InviteFlowState["phase"];
  compose: string;
  sending: string;
}) {
  const showingSending = phase === "sending";
  return (
    <span data-scope="invite-flow" data-part="titles" data-phase={phase}
      className="hub-has-scope hub-scope-invite-flow hub-has-part hub-part-titles"
    >
      <span data-scope="invite-flow" data-part="title-compose" aria-hidden={showingSending || undefined}
        className="hub-has-scope hub-scope-invite-flow hub-has-part hub-part-title-compose"
      >
        {compose}
      </span>
      <span data-scope="invite-flow" data-part="title-sending" aria-hidden={!showingSending || undefined}
        className="hub-has-scope hub-scope-invite-flow hub-has-part hub-part-title-sending"
      >
        {sending}
      </span>
    </span>
  );
}

/**
 * The invite flow (test round 1, wave 3, T41; two plain tabs in T69; per-row actions in the #74
 * follow-up): one dialog for every way into a Space, opened from the Space header's Invite button,
 * the Space menu, the members panel and the voice stage. Friends comes first: every friend not in
 * the Space with their own Invite, spinner, "Sent" or Retry; ticked friends still go in one run
 * through the sending view (`InviteSendingView`); under them "Invites you sent" (`InvitesSent`).
 * Link or code is the Space's own code, its QR and the long link behind a
 * disclosure (`SpaceInviteCode`), worded for the join policy; an invite-only Space has no such tab.
 * Shown only to a holder of `invite`. The session (`inviteFlow.ts`) outlives the dialog: closing it
 * while people are being invited leaves the work running, and a toast tells how it ended.
 */
export function ScopedInviteDialog({
  spaceId,
  spaceName,
  open,
  onClose,
  canManageSpace = false,
  contacts,
}: {
  spaceId: string;
  spaceName: string;
  open: boolean;
  onClose(): void;
  canManageSpace?: boolean;
  contacts: readonly ContactSnapshot[];
}) {
  const { messages } = useI18n();
  const text = messages.inviteFlow;
  const accountId = useLocalAccountId();
  const { flow, state } = useInviteFlow(accountId, spaceId, open);
  const members = useInviteMembers(accountId, spaceId, open);
  const [editing, setEditing] = useState(false);
  const joining = open && editing && canManageSpace;
  const policy = useInviteJoinPolicy(accountId, spaceId, open && !joining);
  const sending = state.phase === "sending";
  const friendsRoot = useRef<HTMLDivElement>(null);
  const sendingPane = useRef<HTMLDivElement>(null);
  const shownPhase = useRef(state.phase);
  const shownFinish = useRef<string | null>(null);
  // m43: a successful run reports as a toast; a failure or a person left out keeps its detailed
  // line in the picker. A run that ended while the dialog was closed already had its toast.
  useEffect(() => {
    if (!isMobileRuntime()) return;
    if (!state.finished) {
      shownFinish.current = null;
      return;
    }
    if (!open || state.carried || state.rows.length === 0) return;
    const summary = summarizeInvites(state.rows, state.skipped);
    if (summary.failed > 0 || state.skipped.length > 0) return;
    const run = state.rows.map((row) => row.person.accountId).join("|");
    if (shownFinish.current === run) return;
    shownFinish.current = run;
    toast.show({ tone: "positive", title: text.toastTitle(0), description: text.summary(summary) });
  }, [open, state, text]);
  // The morph moves focus with it: to the friends list when the view comes back, to the view when
  // it takes over.
  useEffect(() => {
    if (shownPhase.current === state.phase) return;
    shownPhase.current = state.phase;
    if (!open) return;
    const target = state.phase === "sending" ? sendingPane.current : friendsRoot.current;
    target?.focus({ preventScroll: true });
  }, [open, state.phase]);

  if (joining) return (
    <HubDialog open onClose={() => setEditing(false)} title={messages.spaceAdmin.sectionTitles.joining}
      description={spaceName} closeLabel={messages.common.back} size="md" mobilePresentation="compact">
      <ScopedJoiningSettings key={spaceId} spaceId={spaceId} />
    </HubDialog>
  );
  return (
    <HubDialog
      open={open}
      onClose={onClose}
      title={<StackedText phase={state.phase} compose={text.title} sending={text.sendingTitle} />}
      description={
        <StackedText
          phase={state.phase}
          compose={text.description(spaceName)}
          sending={text.sendingDescription}
        />
      }
      size="md"
      closeLabel={messages.scopedSpaces.close}
      busy={sending && inviteInFlight(state.rows)}
      contentProps={{ "data-invite-flow": inviteFlowAttribute(state) }}
    >
      <InviteDialogContent
        state={state}
        flow={flow}
        members={members}
        policy={policy}
        onSettings={canManageSpace ? () => setEditing(true) : undefined}
        contacts={contacts}
        spaceId={spaceId}
        spaceName={spaceName}
        friendsRoot={friendsRoot}
        sendingPane={sendingPane}
      />
    </HubDialog>
  );
}

/**
 * What is inside the dialog: the tabs, and the sending view, stacked so the dialog keeps its size
 * through the morph.
 */
export function InviteDialogContent({
  state,
  flow,
  members,
  policy,
  contacts,
  spaceId,
  spaceName,
  onSettings,
  initialTab = "friends",
  friendsRoot,
  sendingPane,
}: {
  state: InviteFlowState;
  flow: InviteFlow | null;
  members: InviteMembers;
  policy: InvitePolicyState;
  contacts: readonly ContactSnapshot[];
  spaceId: string;
  spaceName: string;
  onSettings?(): void;
  initialTab?: InviteTab;
  friendsRoot?: Ref<HTMLDivElement>;
  sendingPane?: Ref<HTMLDivElement>;
}) {
  const { messages } = useI18n();
  const text = messages.inviteFlow;
  const [chosenTab, setTab] = useState<InviteTab>(initialTab);
  const sentId = useId();
  const sending = state.phase === "sending";
  const candidates = useMemo(
    () => inviteCandidates(contacts, members.memberIds ?? NO_MEMBERS),
    [contacts, members.memberIds],
  );
  const availability = pickerAvailability(members.phase, friendCount(contacts), candidates.length);
  const tabs = inviteTabs(policy);
  const tab = tabs.includes(chosenTab) ? chosenTab : "friends";
  const friends = (
    <div data-scope="invite-flow" data-part="friends"
      className="hub-has-scope hub-scope-invite-flow hub-has-part hub-part-friends"
    >
      <InviteFriends
        ref={friendsRoot}
        candidates={candidates}
        chosen={state.chosen}
        rows={state.rows}
        availability={availability}
        note={pickerNote(state, text, isMobileRuntime())}
        disabled={sending}
        onOtherTab={tabs.includes("link") ? () => setTab("link") : null}
        onToggle={(person: InvitePerson, ticked) =>
          ticked ? flow?.choose(person) : flow?.unchoose(person.accountId)
        }
        onInvite={(person: InvitePerson) => void flow?.invitePerson(person)}
        onInviteChosen={() => void flow?.start()}
        onRetryInvite={(accountId) => void flow?.retry(accountId)}
        onRetry={members.retry}
        onDismissNote={() => flow?.dismissSummary()}
      />
      <section data-scope="invite-flow" data-part="section" aria-labelledby={sentId}
        className="hub-has-scope hub-scope-invite-flow hub-has-part hub-part-section"
      >
        <h3 id={sentId} data-scope="invite-flow" data-part="heading" data-type="section-label"
          className="hub-has-scope hub-scope-invite-flow hub-has-part hub-part-heading"
        >
          {text.sent.heading}
        </h3>
        <InvitesSent
          spaceId={spaceId}
          spaceName={spaceName}
          contacts={contacts}
          delivery={state.delivery}
        />
      </section>
    </div>
  );
  return (
    <div
      data-scope="invite-flow"
      data-part="stage"
      data-phase={state.phase}
      data-busy={sending && inviteInFlight(state.rows) ? "" : undefined}
      className="hub-has-scope hub-scope-invite-flow hub-has-part hub-part-stage"
    >
      <div
        data-scope="invite-flow"
        data-part="pane"
        data-pane="compose"
        inert={sending || undefined}
        aria-hidden={sending || undefined}
        className="hub-has-scope hub-scope-invite-flow hub-has-part hub-part-pane"
      >
        <InviteAdmission key={`${spaceId}:${policy.phase === "ready" ? policy.policy : policy.phase}`}
          spaceId={spaceId} policy={policy} onSettings={onSettings} />
        {tabs.length === 1 ? (
          friends
        ) : (
          <HubTabs
            label={text.tabs.label}
            value={tab}
            onValueChange={(next) => setTab(next === "link" ? "link" : "friends")}
            closeLabel={() => ""}
            items={[
              { id: "friends", label: text.tabs.friends, content: friends },
              {
                id: "link",
                label: text.tabs.link,
                content: <InviteLinkTab spaceId={spaceId} policy={policy} />,
              },
            ]}
          />
        )}
      </div>
      <div
        ref={sendingPane}
        tabIndex={-1}
        data-scope="invite-flow"
        data-part="pane"
        data-pane="sending"
        inert={!sending || undefined}
        aria-hidden={!sending || undefined}
        className="hub-has-scope hub-scope-invite-flow hub-has-part hub-part-pane"
      >
        <InviteSendingView
          rows={state.rows}
          onRetry={(accountId) => void flow?.retry(accountId)}
          onRetryAll={() => flow?.retryAll()}
          onBack={() => flow?.back()}
        />
      </div>
    </div>
  );
}

function InviteAdmission({ spaceId, policy, onSettings }: {
  spaceId: string;
  policy: InvitePolicyState;
  onSettings?(): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const [link, setLink] = useState<Awaited<ReturnType<typeof inviteDialogJoinLinkAction>> | null>(null);
  const [busy, setBusy] = useState(false);
  async function create() {
    setBusy(true);
    setLink(await inviteDialogJoinLinkAction(spaceId, Date.now()));
    setBusy(false);
  }
  return (
    <div className="invite-admission">
      <span data-type="body">{policy.phase === "ready" ? text.joinPolicyLabel(policy.policy)
        : policy.phase === "loading" ? text.joinPolicyLoading : text.errorMessage(policy.errorCode)}</span>
      {onSettings && <HubIconButton size="sm" label={text.joinSettingsOpen} icon={<Settings aria-hidden="true" />}
        data-invite-part="join-settings" onClick={onSettings} />}
      {policy.phase === "ready" && policy.policy !== "invite_only" && !link?.ok && (
        <HubButton size="sm" variant="secondary" disabled={busy} onClick={() => void create()}>
          {busy ? text.joinLinkCreating : text.joinLinkCreate}
        </HubButton>
      )}
      {link?.ok && <HubCopyField value={spaceShareLinkFor(link.linkText)} label={messages.spaceAdmin.joinLinkLabel}
        copyLabel={text.copyLink} copiedLabel={text.copied} failedLabel={text.copyFailed} />}
      {link && !link.ok && <span role="alert">{text.errorMessage(link.errorCode)}</span>}
    </div>
  );
}

/** The Link or code tab: the Space's code once the policy says who it lets in. */
function InviteLinkTab({ spaceId, policy }: { spaceId: string; policy: InvitePolicyState }) {
  const { messages } = useI18n();
  if (policy.phase === "loading") {
    return (
      <div
        data-scope="invite-flow"
        data-part="link-loading"
        role="status"
        aria-label={messages.inviteFlow.share.policyLoading}
        className="hub-has-scope hub-scope-invite-flow hub-has-part hub-part-link-loading"
      >
        <HubSkeleton shape="rect" />
      </div>
    );
  }
  if (policy.phase === "failed") {
    return (
      <p data-scope="invite-flow" data-part="link-error" role="alert"
        className="hub-has-scope hub-scope-invite-flow hub-has-part hub-part-link-error"
      >
        {messages.scopedSpaces.errorMessage(policy.errorCode)}
      </p>
    );
  }
  // An invite-only Space takes no code (`inviteTabs` shows no such tab).
  if (policy.policy === "invite_only") return null;
  return <SpaceInviteCode spaceId={spaceId} policy={policy.policy} />;
}
