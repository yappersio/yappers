import { noteInboxInviteSpace } from "../../app/notifications/inboxInvites";
// The card under a message that holds a Space invitation link (test round 1, T7): what the link
// leads to, in the message that carries it, as on Discord. Join is always there and pressable at
// once: it never waits for a preview. Join fills the join screen with the link and the history
// window the card shows (`openScopedSpaceJoin`), and the reader's own Join there redeems it; the
// card never joins by itself. A Space the reader is known to be in shows Open instead.
//
// The preview (the Space's name, its members and who is online, who invited, when the invitation
// ends) is a look at the link's device (`invitePreviewCache.ts`). Merely showing the row asks
// nothing, except for an invite a friend sent in a direct message: with previews allowed, that
// card looks on its own, never as the reader asking (not `userAsked`) but naming the friend: the
// backend answers it when one of that friend's own devices answers the link, dialed through the
// route direct messages already take to it, so no server the link names learns anything (M-06),
// and answers needsClick for any other link (one a friend passed on), for which the card offers
// Load preview (user-asked, on tap) beside Join. Any other card offers Load preview beside Join
// from the start. With previews off or Private mode on
// the card asks nothing, says why, and Join still goes to the join screen. The card's history
// line is the same control the join preview shows (`JoinHistoryField`, S7).
//
// The card never acts on a stale look: `inviteCardController.ts` looks afresh before Open and Try
// again do anything, takes one look at a time, and drops an answer that arrives after the card
// left the screen.

import { Link2 } from "lucide-react";
import { useEffect, useMemo, useRef, useState, type ReactNode, type Ref } from "react";
import { useNavigate } from "react-router";
import { useStore } from "zustand";

import { openScopedSpaceJoin } from "../../app/open-intents/scopedJoinLinkPrefill";
import { buildSpaceRoute, productLocationState } from "../../app/router/routeDescriptors";
import type { ScopedJoinHistoryChoice } from "../../bridge/scopedHistoryBridge";
import type { ScopedSpaceAvatarSummary } from "../../bridge/scopedSpacesBridge";
import { ScopedSpaceAvatar } from "../scopedSpaces/ScopedSpaceAvatar";
import { SCOPED_SPACE_LIST_KEY } from "../scopedSpaces/scopedSpaceQueryRuntime";
import { useScopedSpaceQuery } from "../scopedSpaces/scopedSpaceQueryStore";
import { useI18n } from "../../i18n/I18nProvider";
import { useGroups } from "../groups/groupData";
import { useGroupLabel } from "../groups/groupMembers";
import { useGroupsCopy } from "../groups/groupsCopy";
import type { MessageCatalog } from "../../i18n/types";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import type { SpaceInviteLinkMessage } from "../messages/messagePresentation";
import { JOIN_HISTORY_DEFAULT, JoinHistoryField } from "../scopedSpaces/JoinHistoryField";

import { createInviteCardController, type InviteAnswer } from "./inviteCardController";
import {
  expiryPhrase,
  inviteCardFacts,
  type InviteCardAction,
  type InviteCardFacts,
  type InviteCardState,
} from "./inviteCardModel";
import { useInvitePreviewSession } from "./invitePreviewSession";
import { createInvitePreviewCache } from "./invitePreviewCache";
import { usePreviewAccess, usePreviewsAllowed, type JoinPreviewAccess } from "./linkPreviewsSettingsStore";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { useSeen } from "./useSeen";

type InviteText = MessageCatalog["messageBody"]["invite"];
const inactivePreviews = createInvitePreviewCache({ preview: async () => { throw new Error("No session"); },
  now: Date.now, current: () => false });

/**
 * The words on a card: its title, its lines under it, and the state that stands where a button
 * would (pure).
 */
export function inviteCardLines(
  facts: InviteCardFacts,
  kind: SpaceInviteLinkMessage["kind"],
  text: InviteText,
  nowMs: number,
  localeTag: string,
  own = false,
): { title: string; lines: string[]; status: string | null } {
  const title = facts.name ?? text.title;
  const lines: string[] = [];
  switch (facts.tone) {
    case "plain":
      // The sender's own card: it says the invitation went out, not what a joiner would read.
      lines.push(own ? text.sent : facts.privateLink ? text.loadHint : text.kind(kind));
      break;
    case "waiting":
      lines.push(text.waiting);
      break;
    case "open":
    case "member": {
      const counts = [
        facts.members === null ? null : text.members(facts.members),
        facts.online === null ? null : text.online(facts.online),
      ].filter((part): part is string => part !== null);
      if (counts.length > 0) lines.push(counts.join(" \u{b7} "));
      const when =
        facts.expiresAtMs === null ? null : expiryPhrase(facts.expiresAtMs, nowMs, localeTag);
      const more = [
        own ? text.sent : null,
        !own && facts.inviter !== null ? text.invitedBy(facts.inviter, kind) : null,
        facts.approval ? text.needsApproval : null,
        when === null ? null : text.expires(when),
      ].filter((part): part is string => part !== null);
      if (more.length > 0) lines.push(more.join(" \u{b7} "));
      break;
    }
    case "expired":
    case "revoked":
    case "notForYou":
    case "invalid":
    case "unreachable":
    case "needsUpdate":
      lines.push(text.details[facts.tone]);
      break;
  }
  const status =
    facts.tone === "member"
      ? text.member
      : facts.tone === "expired" ||
          facts.tone === "revoked" ||
          facts.tone === "notForYou" ||
          facts.tone === "invalid" ||
          facts.tone === "unreachable" ||
          facts.tone === "needsUpdate"
        ? text.states[facts.tone]
        : null;
  return { title, lines, status };
}

export interface InviteCardViewProps {
  facts: InviteCardFacts;
  kind: SpaceInviteLinkMessage["kind"];
  /** A look is under way: Load preview or Try again is busy; Join never is. */
  busy: boolean;
  nowMs: number;
  onAction(): void;
  /** Load preview or Try again. */
  onSecondary?(): void;
  /** Why no preview loads here (previews off, Private mode), shown under the link's kind. */
  note?: string | null;
  /** The window Join carries to the join screen; the line shows only with `showHistory`. */
  history?: ScopedJoinHistoryChoice;
  /** The link can join: the line shows, unless the preview says `fromGrant`. */
  showHistory?: boolean;
  onHistoryChange?(value: ScopedJoinHistoryChoice): void;
  cardRef?: Ref<HTMLDivElement>;
  /** The reader sent this invitation: "Invite sent" and its expiry, never Join or the history line. */
  own?: boolean;
  /** The Space's icon, when the reader is a member and so holds it; initials otherwise. */
  icon?: ReactNode;
}

/** The card as it draws one state. */
export function InviteCardView({
  facts,
  kind,
  busy,
  nowMs,
  onAction,
  onSecondary,
  note = null,
  history = JOIN_HISTORY_DEFAULT,
  showHistory = false,
  onHistoryChange,
  cardRef,
  own = false,
  icon = null,
}: InviteCardViewProps) {
  const { localeTag, messages } = useI18n();
  const text = messages.messageBody.invite;
  const { title, lines, status } = inviteCardLines(facts, kind, text, nowMs, localeTag, own);
  const label = facts.action === "open" ? text.open : text.join;
  const name = facts.name ?? text.title;
  // S35/round 5: a Space whose joiners hold only from their grant offers no
  // window, so the line is left out rather than shown disabled.
  const historyShown = !own && showHistory && facts.historyPolicy !== "fromGrant";
  return (
    <div
      ref={cardRef}
      role="group"
      aria-label={title}
      aria-busy={facts.tone === "waiting" || busy ? true : undefined}
      data-scope="messages-invite"
      data-part="root"
      data-tone={facts.tone}
      className="hub-has-scope hub-scope-messages-invite hub-has-part hub-part-root"
    >
      <span data-scope="messages-invite" data-part="icon" aria-hidden="true"
        className="hub-has-scope hub-scope-messages-invite hub-has-part hub-part-icon"
      >
        {icon !== null ? icon : facts.name === null ? (
          <Link2 focusable={false} />
        ) : (
          <HubAvatar
            name={facts.name}
            seed={facts.spaceId ?? facts.name}
            size="xl"
            standalone={false}
          />
        )}
      </span>
      <span data-scope="messages-invite" data-part="copy"
        className="hub-has-scope hub-scope-messages-invite hub-has-part hub-part-copy"
      >
        <span
          data-scope="messages-invite"
          data-part="title"
          data-type="author"
          dir="auto"
          data-user-text={facts.name === null ? undefined : ""}
          className="hub-has-scope hub-scope-messages-invite hub-has-part hub-part-title"
        >
          {title}
        </span>
        {[...lines, ...(note === null ? [] : [note])].map((line, index) => (
          <span key={index} data-scope="messages-invite" data-part="detail" data-type="caption"
            className="hub-has-scope hub-scope-messages-invite hub-has-part hub-part-detail"
          >
            {line}
          </span>
        ))}
        {status !== null && (
          <span
            data-scope="messages-invite"
            data-part="status"
            data-type="badge"
            data-tone={facts.tone}
            className="hub-has-scope hub-scope-messages-invite hub-has-part hub-part-status"
          >
            {status}
          </span>
        )}
      </span>
      <span data-scope="messages-invite" data-part="side"
        className="hub-has-scope hub-scope-messages-invite hub-has-part hub-part-side"
      >
        {facts.secondary !== null && (
          <HubButton
            type="button"
            variant="secondary"
            size="sm"
            state={busy ? "busy" : "idle"}
            onClick={onSecondary}
          >
            {facts.secondary === "load" ? text.loadPreview : text.retry}
          </HubButton>
        )}
        {facts.action !== null && !(own && facts.action === "join") && (
          <HubButton
            type="button"
            variant="primary"
            size="sm"
            aria-label={
              facts.action === "join"
                ? text.joinLabel(name)
                : facts.action === "open"
                  ? text.openLabel(name)
                  : undefined
            }
            onClick={onAction}
          >
            {label}
          </HubButton>
        )}
      </span>
      {historyShown && (
        <div data-scope="messages-invite" data-part="history"
          className="hub-has-scope hub-scope-messages-invite hub-has-part hub-part-history"
        >
          <JoinHistoryField
            value={history}
            onChange={(value) => onHistoryChange?.(value)}
            phone="select"
          />
        </div>
      )}
    </div>
  );
}

/**
 * Whether a card loads its preview by itself (pure): only an invite a friend sent in a direct
 * message, while previews are allowed, once, and only while it holds no answer yet.
 */
export function inviteCardAutoLoads(card: {
  ownsSession: boolean;
  previews: boolean;
  fromFriend: boolean;
  hasAnswer: boolean;
}): boolean {
  return card.ownsSession && card.previews && card.fromFriend && !card.hasAnswer;
}

/** What the card draws for the look's state (pure); Join is pressable in every one of them. */
export function inviteCardState(
  previews: boolean,
  busy: boolean,
  answer: InviteAnswer | null,
): InviteCardState {
  if (!previews) return { kind: "plain" };
  if (answer === null) return busy ? { kind: "waiting" } : { kind: "notAsked" };
  return answer === "failed" ? { kind: "failed" } : { kind: "answer", preview: answer };
}

/** Why a card loads no preview, under the link's kind (pure): previews off or Private mode. */
export function inviteCardNote(
  previews: boolean,
  access: JoinPreviewAccess,
  notice: MessageCatalog["scopedSpaces"]["joinPreviewNotice"],
): string | null {
  if (previews || access === "allowed") return null;
  return access === "private" ? notice.privateMode : notice.previewsOff;
}

/** Whether `peerAccountId` is one of the reader's accepted friends. */
function useIsFriend(peerAccountId: string | null): boolean {
  return useCanonicalStore((state) => {
    if (peerAccountId === null) return false;
    const load = state.loadState;
    if (load.kind !== "ready" || load.snapshot.account.state !== "ready") return false;
    return load.snapshot.account.contacts.some(
      (contact) => contact.accountId === peerAccountId && contact.state === "accepted",
    );
  });
}

/** The icon of `spaceId` as the Space list holds it, or null when the reader is not in it or it has none. */
function useSpaceIcon(accountId: string, spaceId: string | null): ScopedSpaceAvatarSummary | null {
  const entry = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  if (spaceId === null || entry?.kind !== "spaceList") return null;
  const space = entry.spaces.find((row) => row.spaceId === spaceId && row.isMember);
  return space?.avatar ?? null;
}

export function SpaceInviteCard({
  accountId,
  invite,
  sender = null,
  own = false,
}: {
  accountId: string;
  invite: SpaceInviteLinkMessage;
  /** Who sent the message, in a direct message they sent; null for the reader's own or elsewhere. */
  sender?: string | null;
  /** The reader sent the message: its card says "Invite sent" and offers no Join. */
  own?: boolean;
}) {
  const { messages } = useI18n();
  const previews = usePreviewsAllowed();
  const access = usePreviewAccess();
  const fromFriend = useIsFriend(sender);
  const session = useInvitePreviewSession();
  const ownsSession = session?.accountId === accountId && session.current();
  const navigate = useNavigate();
  const { ref } = useSeen<HTMLDivElement>();
  const { link } = invite;
  const [history, setHistory] = useState<ScopedJoinHistoryChoice>(JOIN_HISTORY_DEFAULT);
  const controller = useMemo(
    () =>
      createInviteCardController({
        link,
        previews: ownsSession ? session.cache : inactivePreviews,
        current: () => session?.accountId === accountId && session.current(),
        openSpace: (spaceId) => {
          void navigate(buildSpaceRoute(spaceId), { state: productLocationState(accountId) });
        },
        prefillJoin: () => openScopedSpaceJoin(accountId, link, navigate, history),
      }),
    [accountId, link, navigate, session, ownsSession, history],
  );
  useEffect(
    () => (ownsSession ? controller.watch() : undefined),
    [controller, ownsSession],
  );
  const answer = useStore(controller.store, (state) => state.answer);
  const busy = useStore(controller.store, (state) => state.busy);
  // A friend's invite loads its preview by itself, once per card, while previews are allowed.
  const autoLoaded = useRef<object | null>(null);
  useEffect(() => {
    if (autoLoaded.current === controller) return;
    if (!inviteCardAutoLoads({ ownsSession, previews, fromFriend,
      hasAnswer: controller.store.getState().answer !== null })) return;
    autoLoaded.current = controller;
    if (sender !== null) void controller.autoLoad(sender);
  }, [controller, fromFriend, ownsSession, previews, sender]);

  // Every answer in hand (a cached one or the one a look just fetched) is shown as it is.
  const state = inviteCardState(previews, busy, answer);
  const groups = useGroups(accountId), label = useGroupLabel(), untitled = useGroupsCopy().untitled;
  // A member reads an unnamed group by its members' names; anyone else by "Group chat".
  const facts = inviteCardFacts(state, spaceId => {
    const group = groups.groups.find(row => row.groupId === spaceId);
    return group ? label(group) : untitled;
  });
  useEffect(() => { if (facts.spaceId) void noteInboxInviteSpace(accountId, link, facts.spaceId).catch(() => {}); }, [accountId, link, facts.spaceId]);

  function press(action: InviteCardAction | null): void {
    if (action === null || !ownsSession || !session.current()) return;
    void controller.press(action);
  }
  const note = inviteCardNote(previews, access, messages.scopedSpaces.joinPreviewNotice);
  // A Space the reader is in holds its icon: the card shows it instead of initials.
  const icon = useSpaceIcon(accountId, facts.spaceId);

  return (
    <InviteCardView
      cardRef={ref}
      facts={facts}
      kind={invite.kind}
      busy={busy}
      nowMs={Date.now()}
      onAction={() => press(facts.action)}
      onSecondary={() => press(facts.secondary)}
      note={note}
      history={history}
      showHistory={
        facts.action === "join" && facts.tone !== "waiting"
      }
      onHistoryChange={setHistory}
      own={own}
      icon={facts.spaceId !== null && icon !== null
        ? <ScopedSpaceAvatar spaceId={facts.spaceId} name={facts.name ?? ""} avatar={icon} size="xl" /> : null}
    />
  );
}
