import { useEffect, useId, useMemo, useRef, type Ref } from "react";

import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";

import { InvitePersonCodes } from "./InvitePersonCodes";
import { InvitePersonPicker } from "./InvitePersonPicker";
import { InviteSendingView, inviteInFlight } from "./InviteSendingView";
import {
  friendCount,
  inviteCandidates,
  pickerAvailability,
  type InvitePerson,
} from "./inviteCandidates";
import type { InviteFlow, InviteFlowState } from "./inviteFlow";
import { pickerNote } from "./inviteNote";
import { ScopedJoinPolicyControls } from "./ScopedJoinPolicyControls";
import {
  useInviteFlow,
  useInviteMembers,
  useLocalAccountId,
  type InviteMembers,
} from "./useInviteFlow";

const NO_MEMBERS: ReadonlySet<string> = new Set();

/**
 * What the dialog's frame is doing, for the looks' morph: the picker, the sending view, or the
 * picker again after a run.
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
    <span data-scope="invite-flow" data-part="titles" data-phase={phase}>
      <span data-scope="invite-flow" data-part="title-compose" aria-hidden={showingSending || undefined}>
        {compose}
      </span>
      <span data-scope="invite-flow" data-part="title-sending" aria-hidden={!showingSending || undefined}>
        {sending}
      </span>
    </span>
  );
}

/**
 * The invite flow (test round 1, wave 3, T41): one dialog for every way into a Space, opened from
 * the Space header's Invite button, the Space menu, the members panel and the voice stage. People
 * come first: a multi-select picker of friends with Cancel and Invite in the same box, where
 * Invite sends each person their own one-person invite as a direct message and the whole dialog
 * morphs into a view that follows every person's invite (`InviteSendingView`), then back with a
 * summary. Sharing it yourself comes second: the Space's invite code, large, with Copy and its QR,
 * the long link behind "Show full link" (`ScopedJoinPolicyControls`, invite variant, and
 * `SpaceInviteCode`), and a code for one person (`InvitePersonCodes`). Shown only to a holder of
 * `invite`. The session (`inviteFlow.ts`) outlives the dialog: closing it while people are being
 * invited leaves the work running, and a toast tells how it ended.
 */
export function ScopedInviteDialog({
  spaceId,
  spaceName,
  open,
  onClose,
  canManageJoinPolicy,
  contacts,
}: {
  spaceId: string;
  spaceName: string;
  open: boolean;
  onClose(): void;
  /** The reader may change the join policy (the owner, `manage_space`). */
  canManageJoinPolicy: boolean;
  contacts: readonly ContactSnapshot[];
}) {
  const { messages } = useI18n();
  const text = messages.inviteFlow;
  const accountId = useLocalAccountId();
  const { flow, state } = useInviteFlow(accountId, spaceId, open);
  const members = useInviteMembers(accountId, spaceId, open);
  const sending = state.phase === "sending";
  const pickerInput = useRef<HTMLInputElement>(null);
  const sendingPane = useRef<HTMLDivElement>(null);
  const shownPhase = useRef(state.phase);
  // The morph moves focus with it: to the picker's field when the view comes back, to the view
  // when it takes over.
  useEffect(() => {
    if (shownPhase.current === state.phase) return;
    shownPhase.current = state.phase;
    if (!open) return;
    const target = state.phase === "sending" ? sendingPane.current : pickerInput.current;
    target?.focus({ preventScroll: true });
  }, [open, state.phase]);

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
        contacts={contacts}
        spaceId={spaceId}
        spaceName={spaceName}
        canManageJoinPolicy={canManageJoinPolicy}
        onCancel={onClose}
        pickerInput={pickerInput}
        sendingPane={sendingPane}
      />
    </HubDialog>
  );
}

/**
 * What is inside the dialog: the picker with the ways to share, and the sending view, stacked so
 * the dialog keeps its size through the morph.
 */
export function InviteDialogContent({
  state,
  flow,
  members,
  contacts,
  spaceId,
  spaceName,
  canManageJoinPolicy,
  onCancel,
  pickerInput,
  sendingPane,
}: {
  state: InviteFlowState;
  flow: InviteFlow | null;
  members: InviteMembers;
  contacts: readonly ContactSnapshot[];
  spaceId: string;
  spaceName: string;
  canManageJoinPolicy: boolean;
  onCancel(): void;
  pickerInput?: Ref<HTMLInputElement>;
  sendingPane?: Ref<HTMLDivElement>;
}) {
  const { messages } = useI18n();
  const text = messages.inviteFlow;
  const shareId = useId();
  const personId = useId();
  const sending = state.phase === "sending";
  const candidates = useMemo(
    () => inviteCandidates(contacts, members.memberIds ?? NO_MEMBERS),
    [contacts, members.memberIds],
  );
  const availability = pickerAvailability(members.phase, friendCount(contacts), candidates.length);
  const note = pickerNote(state, text);
  return (
    <div
      data-scope="invite-flow"
      data-part="stage"
      data-phase={state.phase}
      data-busy={sending && inviteInFlight(state.rows) ? "" : undefined}
    >
      <div
        data-scope="invite-flow"
        data-part="pane"
        data-pane="compose"
        inert={sending || undefined}
        aria-hidden={sending || undefined}
      >
        <InvitePersonPicker
          ref={pickerInput}
          candidates={candidates}
          chosen={state.chosen}
          availability={availability}
          note={note}
          disabled={sending}
          onChoose={(person: InvitePerson) => flow?.choose(person)}
          onRemove={(accountId) => flow?.unchoose(accountId)}
          onCancel={onCancel}
          onInvite={() => void flow?.start()}
          onRetry={members.retry}
          onDismissNote={() => flow?.dismissSummary()}
        />
        <section data-scope="invite-flow" data-part="section" aria-labelledby={shareId}>
          <h3 id={shareId} data-scope="invite-flow" data-part="heading" data-type="section-label">
            {text.share.heading}
          </h3>
          <ScopedJoinPolicyControls spaceId={spaceId} variant="invite" canManage={canManageJoinPolicy} />
        </section>
        <section data-scope="invite-flow" data-part="section" aria-labelledby={personId}>
          <h3 id={personId} data-scope="invite-flow" data-part="heading" data-type="section-label">
            {text.person.heading}
          </h3>
          <InvitePersonCodes
            spaceId={spaceId}
            spaceName={spaceName}
            contacts={contacts}
            memberIds={members.memberIds}
          />
        </section>
      </div>
      <div
        ref={sendingPane}
        tabIndex={-1}
        data-scope="invite-flow"
        data-part="pane"
        data-pane="sending"
        inert={!sending || undefined}
        aria-hidden={!sending || undefined}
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
