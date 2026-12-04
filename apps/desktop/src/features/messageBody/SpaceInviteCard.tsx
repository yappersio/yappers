import { noteInboxInviteSpace } from "../../app/notifications/inboxInvites";
// The card under a message that holds a Space invitation link (test round 1, T7): what the link
// leads to, in the message that carries it, as on Discord. Showing the row asks nothing: the card
// offers Load preview, and only that press (or Join, Open or Try again) asks the link for its
// preview (`invitePreviewCache.ts`). It then shows the Space's name, its members and who is
// online, who invited, and when the invitation ends, with Join, or Open for a Space the reader is
// in, or the state of a link that cannot be used (expired, revoked, not for this account, invalid,
// unreachable). Join runs the existing join flow: it fills the join screen with the link and the
// history window the card shows (`openScopedSpaceJoin`), and the reader's own Join there redeems
// it; the card never joins by itself. The card's history line is the same control the join
// preview shows (`JoinHistoryField`, S7). With previews off or refused by Private mode the card
// asks nothing and only says what kind of link it is.
//
// The card never acts on what it showed a while ago: `inviteCardController.ts` looks afresh before
// Join, Open and Try again do anything (a Space the reader has joined meanwhile, on this or another
// device, opens instead of joining; a link that has run out or been taken back shows its new state
// and goes nowhere), takes one press at a time, and drops an answer that arrives after the card
// left the screen.

import { Link2 } from "lucide-react";
import { useEffect, useMemo, useState, type Ref } from "react";
import { useNavigate } from "react-router";
import { useStore } from "zustand";

import { openScopedSpaceJoin } from "../../app/open-intents/scopedJoinLinkPrefill";
import { buildSpaceRoute, productLocationState } from "../../app/router/routeDescriptors";
import type { ScopedJoinHistoryChoice } from "../../bridge/scopedHistoryBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { useGroups } from "../groups/groupData";
import { useGroupLabel } from "../groups/groupMembers";
import { useGroupsCopy } from "../groups/groupsCopy";
import type { MessageCatalog } from "../../i18n/types";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import type { SpaceInviteLinkMessage } from "../messages/messagePresentation";
import { JOIN_HISTORY_DEFAULT, JoinHistoryField } from "../scopedSpaces/JoinHistoryField";

import { createInviteCardController } from "./inviteCardController";
import {
  expiryPhrase,
  inviteCardFacts,
  type InviteCardFacts,
  type InviteCardState,
} from "./inviteCardModel";
import { useInvitePreviewSession } from "./invitePreviewSession";
import { createInvitePreviewCache } from "./invitePreviewCache";
import { usePreviewsAllowed } from "./linkPreviewsSettingsStore";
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
): { title: string; lines: string[]; status: string | null } {
  const title = facts.name ?? text.title;
  const lines: string[] = [];
  switch (facts.tone) {
    case "plain":
      lines.push(facts.action === "load" ? text.loadHint : text.kind(kind));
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
        facts.inviter === null ? null : text.invitedBy(facts.inviter, kind),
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
  /** A look is under way: the button is busy. */
  busy: boolean;
  nowMs: number;
  onAction(): void;
  /** The window Join carries to the join screen; the line shows only with `showHistory`. */
  history?: ScopedJoinHistoryChoice;
  /** The link can join: the line shows, unless the preview says `fromGrant`. */
  showHistory?: boolean;
  onHistoryChange?(value: ScopedJoinHistoryChoice): void;
  cardRef?: Ref<HTMLDivElement>;
}

/** The card as it draws one state. */
export function InviteCardView({
  facts,
  kind,
  busy,
  nowMs,
  onAction,
  history = JOIN_HISTORY_DEFAULT,
  showHistory = false,
  onHistoryChange,
  cardRef,
}: InviteCardViewProps) {
  const { localeTag, messages } = useI18n();
  const text = messages.messageBody.invite;
  const { title, lines, status } = inviteCardLines(facts, kind, text, nowMs, localeTag);
  const label =
    facts.action === "open"
      ? text.open
      : facts.action === "retry"
        ? text.retry
        : facts.action === "load"
          ? text.loadPreview
          : text.join;
  const name = facts.name ?? text.title;
  // S35/round 5: a Space whose joiners hold only from their grant offers no
  // window, so the line is left out rather than shown disabled.
  const historyShown = showHistory && facts.historyPolicy !== "fromGrant";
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
        {facts.name === null ? (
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
        {lines.map((line, index) => (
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
        {facts.action !== null && (
          <HubButton
            type="button"
            variant={facts.action === "join" ? "primary" : "secondary"}
            size="sm"
            state={busy ? "busy" : "idle"}
            disabled={facts.actionDisabled}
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

export function SpaceInviteCard({
  accountId,
  invite,
}: {
  accountId: string;
  invite: SpaceInviteLinkMessage;
}) {
  const previews = usePreviewsAllowed();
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

  // Showing the card never dials: with previews allowed it offers Load preview, and every
  // answer in hand (a cached one or the one a press just fetched) is shown as it is.
  const state: InviteCardState = !previews
    ? { kind: "plain" }
    : answer === null
      ? { kind: "notAsked" }
      : answer === "failed"
        ? { kind: "failed" }
        : { kind: "answer", preview: answer };
  const groups = useGroups(accountId), label = useGroupLabel(), untitled = useGroupsCopy().untitled;
  // A member reads an unnamed group by its members' names; anyone else by "Group chat".
  const facts = inviteCardFacts(state, spaceId => {
    const group = groups.groups.find(row => row.groupId === spaceId);
    return group ? label(group) : untitled;
  });
  useEffect(() => { if (facts.spaceId) void noteInboxInviteSpace(accountId, link, facts.spaceId).catch(() => {}); }, [accountId, link, facts.spaceId]);

  function press(): void {
    if (!ownsSession || !session.current()) return;
    if (facts.action === null || facts.actionDisabled) return;
    // With previews off there is nothing to look at: the join screen does the asking.
    if (!previews) openScopedSpaceJoin(accountId, link, navigate, history);
    else void controller.press(facts.action);
  }

  return (
    <InviteCardView
      cardRef={ref}
      facts={facts}
      kind={invite.kind}
      busy={busy}
      nowMs={Date.now()}
      onAction={press}
      history={history}
      showHistory={
        (facts.action === "join" || facts.action === "load") && facts.tone !== "waiting"
      }
      onHistoryChange={setHistory}
    />
  );
}
