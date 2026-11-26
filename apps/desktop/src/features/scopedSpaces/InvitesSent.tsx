// "Invites you sent" (test round T69): under the Friends tab, every targeted invite this account
// signed in the Space with its current state, and Revoke while it can still be used. The codes for
// one person this device made before the dialog lost that block are listed here too, merged with
// their signed invite (`sentInvites.ts`). Revoke is confirmed; it also clears the invite from the
// session's reuse cache first, so no later send carries it.

import { Copy, KeyRound, RefreshCw } from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useState, useSyncExternalStore } from "react";

import type { ContactSnapshot } from "../../bridge/backend";
import {
  scopedTargetedInvites,
  type TargetedInvitesBinding,
} from "../../bridge/scopedTargetedInvitesBridge";
import { spaceShortCodes } from "../../bridge/shortCodesBridge";
import { listenForInvalidations } from "../../bridge/stateEvents";
import { useI18n } from "../../i18n/I18nProvider";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { canonicalStore, useCanonicalStore } from "../../state/canonical/canonicalStore";
import { appLockStore } from "../lock/appLockStore";
import { useCopyAction } from "../shortCodes/ShortCodeCard";

import { personNameOf } from "./inviteCandidates";
import type { InviteDelivery } from "./inviteFlow";
import { forgetRevokedInvite } from "./inviteFlowRegistry";
import { remainingTime } from "./inviteShare";
import {
  EMPTY_PERSON_CODE_BOOK,
  loadPersonCodeBook,
  pruneRecordedPersonCodes,
  savePersonCodeBook,
  type PersonCodeBook,
} from "./personCodes";
import { cancelScopedInviteAction } from "./scopedMemberActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { sentInvites, sentInvitesAuthority, sentInvitesBinding, type SentInvite } from "./sentInvites";
import { createSentInvitesQuery, type SentInvitesState } from "./sentInvitesQuery";
import { clockTimeFormat } from "../../i18n/format";

export interface InvitesSentProps {
  spaceId: string;
  spaceName: string;
  contacts: readonly ContactSnapshot[];
  /** This session's evidence of each invite's message (`InviteFlowState.delivery`). */
  delivery: Readonly<Record<string, InviteDelivery>>;
}

/** The list for the reader on screen; a new reader (account, device, generation) starts afresh. */
export function InvitesSent(props: InvitesSentProps) {
  const key = useCanonicalStore((state) => {
    const found = sentInvitesBinding(state, props.spaceId);
    return found === null
      ? null
      : `${found.accountId}:${found.localDeviceId}:${found.localDeviceGeneration}`;
  });
  const binding = key === null ? null : sentInvitesBinding(canonicalStore.getState(), props.spaceId);
  if (key === null || binding === null) return null;
  return <BoundInvitesSent key={key} binding={binding} {...props} />;
}

function BoundInvitesSent({
  binding,
  spaceId,
  spaceName,
  contacts,
  delivery,
}: InvitesSentProps & { binding: TargetedInvitesBinding }) {
  const { messages } = useI18n();
  const text = messages.inviteFlow.sent;
  const confirm = useConfirm();
  const { accountId, localDeviceId, localDeviceGeneration } = binding;
  const query = useMemo(() => {
    const reader = { accountId, localDeviceId, localDeviceGeneration, spaceId };
    return createSentInvitesQuery(reader, {
      authority: () =>
        sentInvitesAuthority(
          reader,
          canonicalStore.getState(),
          appLockStore.getState(),
          scopedSpaceQueryStore.getState(),
        ),
      subscribeAuthority(listener) {
        const account = canonicalStore.subscribe(listener);
        const lock = appLockStore.subscribe(listener);
        const spaces = scopedSpaceQueryStore.subscribe(listener);
        return () => {
          account();
          lock();
          spaces();
        };
      },
      listen: listenForInvalidations,
      read: scopedTargetedInvites,
      readCodes: spaceShortCodes,
    });
  }, [accountId, localDeviceId, localDeviceGeneration, spaceId]);
  const state = useSyncExternalStore(query.subscribe, query.getSnapshot, query.getSnapshot);
  useLayoutEffect(() => {
    query.start();
    return () => query.stop();
  }, [query]);
  // The names this device wrote down for its codes; an entry whose invite has no live code left
  // goes, as the codes for one person always did.
  const [book, setBook] = useState<PersonCodeBook>(EMPTY_PERSON_CODE_BOOK);
  const { phase, codes } = state;
  useEffect(() => {
    if (phase !== "ready") return;
    const stored = loadPersonCodeBook();
    const kept = pruneRecordedPersonCodes(stored, spaceId, codes, Date.now());
    if (kept !== stored) savePersonCodeBook(kept);
    setBook(kept);
  }, [codes, phase, spaceId]);

  function revoke(invite: SentInvite, name: string | null) {
    void confirm({
      title: name === null ? text.revokeTitleSomeone : text.revokeTitle(name),
      description: text.revokeDetail,
      confirmLabel: text.revokeConfirm,
      tone: "danger",
      action: async () => {
        // Before the backend answers: a send in this session never carries it again either way.
        forgetRevokedInvite(accountId, spaceId, invite.inviteOperationId);
        const result = await cancelScopedInviteAction(spaceId, invite.inviteOperationId);
        // An invite that is already gone is what was asked for.
        if (!result.ok && result.errorCode !== "scoped_not_found") {
          return { ok: false, message: messages.scopedSpaces.errorMessage(result.errorCode) };
        }
        query.refresh();
        return { ok: true };
      },
    });
  }

  return (
    <InvitesSentView
      state={state}
      spaceId={spaceId}
      spaceName={spaceName}
      contacts={contacts}
      book={book}
      delivery={delivery}
      nowMs={Date.now()}
      onRevoke={revoke}
      onRetry={query.refresh}
      onMore={query.more}
    />
  );
}

export interface InvitesSentViewProps {
  state: SentInvitesState;
  spaceId: string;
  spaceName: string;
  contacts: readonly ContactSnapshot[];
  book: PersonCodeBook;
  delivery: Readonly<Record<string, InviteDelivery>>;
  nowMs: number;
  onRevoke(invite: SentInvite, name: string | null): void;
  onRetry(): void;
  onMore(): void;
}

export function InvitesSentView({
  state,
  spaceId,
  spaceName,
  contacts,
  book,
  delivery,
  nowMs,
  onRevoke,
  onRetry,
  onMore,
}: InvitesSentViewProps) {
  const { messages } = useI18n();
  const text = messages.inviteFlow.sent;
  const invites = sentInvites({
    spaceId,
    rows: state.rows,
    codes: state.codes,
    book,
    delivery,
    nowMs,
  });
  let body;
  if (state.phase === "loading" && invites.length === 0) {
    body = (
      <div data-scope="invite-sent" data-part="loading" role="status" aria-label={text.loading}
        className="hub-has-scope hub-scope-invite-sent hub-has-part hub-part-loading"
      >
        <HubSkeleton shape="line" width="long" />
        <HubSkeleton shape="line" width="short" />
      </div>
    );
  } else if (state.phase === "error") {
    body = (
      <div data-scope="invite-sent" data-part="empty"
        className="hub-has-scope hub-scope-invite-sent hub-has-part hub-part-empty"
      >
        <p data-scope="invite-sent" data-part="message" role="alert"
          className="hub-has-scope hub-scope-invite-sent hub-has-part hub-part-message"
        >
          {messages.scopedSpaces.errorMessage(state.errorCode ?? "")}
        </p>
        <HubButton
          type="button"
          variant="secondary"
          size="sm"
          icon={<RefreshCw aria-hidden="true" size={14} />}
          onClick={onRetry}
        >
          {messages.inviteFlow.share.retry}
        </HubButton>
      </div>
    );
  } else if (state.phase === "unavailable") {
    body = (
      <p data-scope="invite-sent" data-part="none" data-type="caption"
        className="hub-has-scope hub-scope-invite-sent hub-has-part hub-part-none"
      >
        {text.unavailable}
      </p>
    );
  } else if (invites.length === 0 && state.nextCursor === null) {
    body = (
      <p data-scope="invite-sent" data-part="none" data-type="caption"
        className="hub-has-scope hub-scope-invite-sent hub-has-part hub-part-none"
      >
        {text.none}
      </p>
    );
  } else {
    body = (
      <ul aria-label={text.heading} data-scope="invite-sent" data-part="list" role="list"
        className="hub-has-scope hub-scope-invite-sent hub-has-part hub-part-list"
      >
        {invites.map((invite) => (
          <SentInviteRow
            key={invite.inviteOperationId}
            invite={invite}
            name={invite.targetAccountId === null ? null : personNameOf(contacts, invite.targetAccountId)}
            spaceName={spaceName}
            nowMs={nowMs}
            onRevoke={onRevoke}
          />
        ))}
      </ul>
    );
  }
  const more = state.phase === "ready" && state.nextCursor !== null;
  return (
    <div data-scope="invite-sent" data-part="root" aria-busy={state.pending || undefined}
      className="hub-has-scope hub-scope-invite-sent hub-has-part hub-part-root"
    >
      {body}
      {state.phase === "ready" && state.partial && (
        <p data-scope="invite-sent" data-part="partial" data-type="caption"
          className="hub-has-scope hub-scope-invite-sent hub-has-part hub-part-partial"
        >
          {more ? text.partialMore : text.partial}
        </p>
      )}
      {more && (
        <HubButton type="button" variant="ghost" size="sm" state={Boolean(state.pending) ? "busy" : "idle"} onClick={onMore}>
          {text.more}
        </HubButton>
      )}
    </div>
  );
}

function SentInviteRow({
  invite,
  name,
  spaceName,
  nowMs,
  onRevoke,
}: {
  invite: SentInvite;
  name: string | null;
  spaceName: string;
  nowMs: number;
  onRevoke(invite: SentInvite, name: string | null): void;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.inviteFlow.sent;
  const share = messages.inviteFlow.share;
  const copy = useCopyAction(share.copied);
  const remaining = remainingTime(invite.expiresAtMs, nowMs);
  const until = (
    remaining.unit === "days" || remaining.unit === "expired"
      ? new Intl.DateTimeFormat(localeTag, { month: "short", day: "numeric" })
      : clockTimeFormat(localeTag)
  ).format(invite.expiresAtMs);
  const state =
    invite.state === "available" || invite.state === "unknown"
      ? `${text.state(invite.state)} ${share.works(remaining, until)}`
      : text.state(invite.state);
  // A code for one person was shared by hand: no message of this session speaks for it.
  const showDelivery = invite.code === null || invite.delivery !== "unknown";
  const code = invite.code;
  return (
    <li data-scope="invite-sent" data-part="item" data-state={invite.state}
      className="hub-has-scope hub-scope-invite-sent hub-has-part hub-part-item"
    >
      {invite.targetAccountId === null ? (
        <span data-scope="invite-sent" data-part="blank" aria-hidden="true"
          className="hub-has-scope hub-scope-invite-sent hub-has-part hub-part-blank"
        >
          <KeyRound size={16} />
        </span>
      ) : (
        <HubAvatar seed={invite.targetAccountId} name={name ?? ""} size="md" standalone={false} />
      )}
      <div data-scope="invite-sent" data-part="who"
        className="hub-has-scope hub-scope-invite-sent hub-has-part hub-part-who"
      >
        <span data-scope="invite-sent" data-part="name" data-type="author" data-truncate=""
          className="hub-has-scope hub-scope-invite-sent hub-has-part hub-part-name"
        >
          {name ?? text.someone}
        </span>
        <span data-scope="invite-sent" data-part="state" data-type="caption"
          className="hub-has-scope hub-scope-invite-sent hub-has-part hub-part-state"
        >
          {state}
        </span>
        {showDelivery && (
          <span
            data-scope="invite-sent"
            data-part="delivery"
            data-delivery={invite.delivery}
            data-type="caption"
            className="hub-has-scope hub-scope-invite-sent hub-has-part hub-part-delivery"
          >
            {text.delivery(invite.delivery)}
          </span>
        )}
      </div>
      {code !== null && (
        <p data-scope="invite-sent" data-part="code" translate="no"
          className="hub-has-scope hub-scope-invite-sent hub-has-part hub-part-code"
        >
          {code}
        </p>
      )}
      <div data-scope="invite-sent" data-part="actions"
        className="hub-has-scope hub-scope-invite-sent hub-has-part hub-part-actions"
      >
        {code !== null && (
          <HubButton
            type="button"
            variant="secondary"
            size="xs"
            icon={<Copy aria-hidden="true" size={12} />}
            state={copy.state}
            doneLabel={share.copied}
            aria-label={name === null ? text.copyLabelSomeone : text.copyLabel(name)}
            onClick={() =>
              copy.copy(
                text.codeInvitation(
                  spaceName === "" ? share.thisSpace : spaceName,
                  code,
                  messages.scopedSpaces.joinWithLink,
                ),
              )
            }
          >
            {text.copy}
          </HubButton>
        )}
        {invite.canRevoke && (
          <HubButton
            type="button"
            variant="ghost"
            size="xs"
            aria-label={name === null ? text.revokeLabelSomeone : text.revokeLabel(name)}
            onClick={() => onRevoke(invite, name)}
          >
            {text.revoke}
          </HubButton>
        )}
      </div>
    </li>
  );
}
