// The one identity element of every place the reader decides about someone else's account (owner,
// 2026-10-24): what the reader's own records vouch for (`useAccountHints`) as hints, then the
// account's code (`accountFingerprint`), which copies the full account id. A name or a note the
// person chose shows beside it as their own words; nothing here comes from them, and a name that
// reads as a friend's on another account is said to be one (`NotFriendMark` beside names in
// timelines and member lists).

import { Ban, Fingerprint, History, Link2, TriangleAlert, UserCheck, UserX, UsersRound } from "lucide-react";
import { Fragment, type ReactNode } from "react";

import type { ContactSnapshot } from "../../../bridge/backend";
import type { AccountHint } from "../../../features/people/accountRelations";
import { impersonatedFriendInLists } from "../../../features/people/nameMatch";
import { useAccountHints, type AccountHintContext } from "../../../features/people/useAccountHints";
import { useI18n } from "../../../i18n/I18nProvider";
import type { MessageCatalog } from "../../../i18n/types";
import { useCanonicalStore } from "../../../state/canonical/canonicalStore";
import { writeClipboardText } from "../../browser/writeClipboardText";
import { accountFingerprint, accountIdGroups } from "../../format/accountFingerprint";
import { toast } from "../overlay/toast";
import { HubButton } from "../primitive/HubButton";
import { HubTooltip } from "../primitive/HubTooltip";

type IdentityText = MessageCatalog["people"]["identity"];

const NO_CONTACTS: readonly ContactSnapshot[] = [];

/** A part's anatomy hooks (`data-scope`/`data-part` and their classes), which every look styles. */
const part = (name: string) => ({
  "data-scope": "account-identity",
  "data-part": name,
  className: `hub-has-scope hub-scope-account-identity hub-has-part hub-part-${name}`,
});

/**
 * `accountId`'s hints and code, the hints read for the decision `context` names. `trailing` is a
 * profile's own chip (the "Trusted" tag), an `<li>` or nothing, right after the friendship hint.
 */
export function AccountIdentity({
  accountId,
  spaceId = null,
  linkOperationId = null,
  claimedName = null,
  trailing = null,
}: { accountId: string; trailing?: ReactNode } & AccountHintContext) {
  const hints = useAccountHints(accountId, { spaceId, linkOperationId, claimedName });
  return <AccountIdentityView accountId={accountId} hints={hints} trailing={trailing} />;
}

/** A confirmation's `details` about `accountId`: its identity first, then whatever else it asks (`rest`). */
export function accountIdentityDetails(
  accountId: string,
  context: AccountHintContext = {},
  rest?: ReactNode,
): ReactNode {
  return (
    <div {...part("details")}>
      <AccountIdentity accountId={accountId} {...context} />
      {rest}
    </div>
  );
}

function AccountIdentityView({ accountId, hints, trailing }: {
  accountId: string;
  hints: readonly AccountHint[];
  trailing: ReactNode;
}) {
  const { messages } = useI18n();
  const text = messages.people.identity;
  return (
    <div {...part("root")}>
      {(hints.length > 0 || trailing !== null) && (
        <ul {...part("hints")} aria-label={text.hintsLabel}>
          {hints.map((hint) => (
            <Fragment key={hint.kind}>
              <li {...part("hint")} data-kind={hint.kind} data-tone={hintTone(hint)}>
                {hintIcon(hint)}
                <span {...part("hint-text")}>{hintWords(hint, text)}</span>
              </li>
              {hint.kind === "friend" && trailing}
            </Fragment>
          ))}
          {!hints.some((hint) => hint.kind === "friend") && trailing}
        </ul>
      )}
      <AccountCode accountId={accountId} />
    </div>
  );
}

/**
 * One plain line for a list row whose own press opens the person: the strongest hint and the
 * account code. The card the row opens shows the rest and copies the code.
 */
export function AccountIdentityLine({
  accountId,
  claimedName = null,
}: {
  accountId: string;
  /** The name the row shows for the account, its own words. */
  claimedName?: string | null;
}) {
  const { messages } = useI18n();
  const first = useAccountHints(accountId, { claimedName })[0];
  return (
    <span {...part("line")}>
      {first !== undefined && (
        <>
          <span {...part("line-hint")} data-tone={hintTone(first)}>
            {hintWords(first, messages.people.identity)}
          </span>
          <span {...part("line-dot")} aria-hidden="true">
            {" · "}
          </span>
        </>
      )}
      <span {...part("line-code")} data-numeric="" translate="no">
        <CodeHalves code={accountFingerprint(accountId)} />
      </span>
    </span>
  );
}

/**
 * The mark beside a name in a timeline or a member list when its account is not the reader's
 * friend but shows a friend's name (`impersonatedFriend`): the full warning is its tooltip and its
 * accessible name.
 */
export function NotFriendMark({ friendName }: { friendName: string }) {
  const { messages } = useI18n();
  const label = messages.people.identity.notFriendLabel(friendName);
  return (
    <HubTooltip kind="label" label={label}>
      <span {...part("not-friend-mark")} role="img" aria-label={label}>
        <TriangleAlert aria-hidden="true" size={13} />
      </span>
    </HubTooltip>
  );
}

/**
 * The mark beside a name in a Space timeline or member list when another member shows the
 * same name (`memberNameIndex`): a warning without claiming the account is a stranger.
 */
export function SameNameMemberMark() {
  const { messages } = useI18n();
  const label = messages.people.identity.sameNameMember;
  return (
    <HubTooltip kind="label" label={label}>
      <span {...part("not-friend-mark")} role="img" aria-label={label}>
        <TriangleAlert aria-hidden="true" size={13} />
      </span>
    </HubTooltip>
  );
}

/**
 * `NotFriendMark` for `accountId` shown as `name` in a list, or nothing: one memo lookup per
 * render, and only for a friend's distinctive name (`impersonatedFriendInLists`).
 */
export function useNotFriendMark(accountId: string, name: string | null): ReactNode {
  const contacts = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.contacts
      : NO_CONTACTS,
  );
  const friend = impersonatedFriendInLists(contacts, accountId, name);
  return friend === null ? null : <NotFriendMark friendName={friend.name} />;
}

/** The account's code as a button: a press copies the full id and says so in a toast. */
function AccountCode({ accountId }: { accountId: string }) {
  const { messages } = useI18n();
  const text = messages.people.identity;
  const code = accountFingerprint(accountId);

  async function copy() {
    try {
      if (!(await writeClipboardText(accountId))) return;
      toast.show({ tone: "positive", title: text.copied, dedupeKey: "account-code-copied" });
    } catch {
      toast.show({ tone: "danger", title: text.copyFailed, dedupeKey: "account-code-copied" });
    }
  }

  return (
    <HubTooltip
      kind="description"
      content={
        <span {...part("full")}>
          <span {...part("full-label")}>{text.fullCode}</span>
          <span {...part("full-id")} translate="no">
            {accountIdGroups(accountId)}
          </span>
        </span>
      }
    >
      <HubButton
        type="button"
        variant="ghost"
        size="xs"
        className="hub-account-code"
        data-account-code=""
        translate="no"
        aria-label={text.copyCode(code)}
        onClick={() => void copy()}
      >
        {/* The chip draws itself, so it lines up with the hints while the press target stays whole. */}
        <span {...part("code-chip")}>
          <Fingerprint aria-hidden="true" size={14} />
          <span {...part("code")} data-numeric="">
            <CodeHalves code={code} />
          </span>
        </span>
      </HubButton>
    </HubTooltip>
  );
}

/** A code's two halves, so a narrow column breaks it between them and never inside a group. */
function CodeHalves({ code }: { code: string }) {
  return (
    <>
      <span {...part("code-half")}>{code.slice(0, 9)}</span>{" "}
      <span {...part("code-half")}>{code.slice(10)}</span>
    </>
  );
}

/** A friend's own standing is the strongest; a ban or a removal warns; the rest are plain facts. */
function hintTone(hint: AccountHint): "trusted" | "warning" | "neutral" {
  switch (hint.kind) {
    case "friend":
      return "trusted";
    case "notFriend":
    case "sameNameMember":
    case "blocked":
    case "bannedBefore":
    case "removedBefore":
      return "warning";
    case "inviteLink":
    case "sharedSpaces":
      return "neutral";
  }
}

function hintIcon(hint: AccountHint): ReactNode {
  const props = { "aria-hidden": true, size: 14 } as const;
  switch (hint.kind) {
    case "notFriend":
    case "sameNameMember":
      return <TriangleAlert {...props} />;
    case "friend":
      return <UserCheck {...props} />;
    case "blocked":
      return <UserX {...props} />;
    case "inviteLink":
      return <Link2 {...props} />;
    case "sharedSpaces":
      return <UsersRound {...props} />;
    case "bannedBefore":
      return <Ban {...props} />;
    case "removedBefore":
      return <History {...props} />;
  }
}

/** Where a catalog sentence puts a name, to set the name apart as the person's own text. */
const NAME_SLOT = " ";

/** A hint's words; a name in it is user text, shown as typed. */
function hintWords(hint: AccountHint, text: IdentityText): ReactNode {
  const name = (value: string) => (
    <span {...part("hint-name")} data-user-text="" dir="auto">
      {value}
    </span>
  );
  switch (hint.kind) {
    case "notFriend": {
      // The warning leads, so a row too narrow for the whole line never reads as "your friend";
      // the sentence is the catalog's, the name inside it the person's own text.
      const [before = "", after = ""] = text.notFriendLabel(NAME_SLOT).split(NAME_SLOT);
      return <>{before}{name(hint.friendName)}{after}</>;
    }
    case "sameNameMember":
      return text.sameNameMember;
    case "friend":
      return <>{text.friend}{hint.name !== null && <> {name(hint.name)}</>}</>;
    case "blocked":
      return text.blocked;
    case "inviteLink":
      if (hint.own) return text.ownLink;
      return hint.creatorName === null ? text.unnamedLink : <>{text.memberLink} {name(hint.creatorName)}</>;
    case "sharedSpaces":
      return (
        <>
          {text.sharedSpaces(hint.spaces.length)} {name(hint.spaces[0]!.name)}
          {hint.spaces.length > 1 && <span data-numeric=""> +{hint.spaces.length - 1}</span>}
        </>
      );
    case "bannedBefore":
      return text.bannedBefore;
    case "removedBefore":
      return text.removedBefore;
  }
}
