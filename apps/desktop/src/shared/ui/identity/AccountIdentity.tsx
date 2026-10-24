// The one identity element of every place the reader decides about someone else's account (owner,
// 2026-10-24): what the reader's own records vouch for (`useAccountHints`) as hints, then the
// account's code (`accountFingerprint`), which copies the full account id. A name or a note the
// person chose shows beside it as their own words; nothing here comes from them.

import { Ban, Fingerprint, History, Link2, UserCheck, UserX, UsersRound } from "lucide-react";
import type { ReactNode } from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import type { MessageCatalog } from "../../../i18n/types";
import { writeClipboardText } from "../../browser/writeClipboardText";
import { accountFingerprint, accountIdGroups } from "../../format/accountFingerprint";
import { toast } from "../overlay/toast";
import { HubButton } from "../primitive/HubButton";
import { HubTooltip } from "../primitive/HubTooltip";
import type { AccountHint } from "../../../features/people/accountRelations";
import { useAccountHints, type AccountHintContext } from "../../../features/people/useAccountHints";

type IdentityText = MessageCatalog["people"]["identity"];

/** A part's anatomy hooks (`data-scope`/`data-part` and their classes), which every look styles. */
const part = (name: string) => ({
  "data-scope": "account-identity",
  "data-part": name,
  className: `hub-has-scope hub-scope-account-identity hub-has-part hub-part-${name}`,
});

/** `accountId`'s hints and code, the hints read for the decision `context` names. */
export function AccountIdentity({
  accountId,
  spaceId = null,
  linkOperationId = null,
}: { accountId: string } & AccountHintContext) {
  const hints = useAccountHints(accountId, { spaceId, linkOperationId });
  return <AccountIdentityView accountId={accountId} hints={hints} />;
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

function AccountIdentityView({ accountId, hints }: { accountId: string; hints: readonly AccountHint[] }) {
  const { messages } = useI18n();
  const text = messages.people.identity;
  return (
    <div {...part("root")}>
      {hints.length > 0 && (
        <ul {...part("hints")} aria-label={text.hintsLabel}>
          {hints.map((hint) => (
            <li key={hint.kind} {...part("hint")} data-kind={hint.kind} data-tone={hintTone(hint)}>
              {hintIcon(hint)}
              <span {...part("hint-text")}>{hintWords(hint, text)}</span>
            </li>
          ))}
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
export function AccountIdentityLine({ accountId }: { accountId: string }) {
  const { messages } = useI18n();
  const first = useAccountHints(accountId)[0];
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
        variant="quiet"
        size="xs"
        className="hub-account-code"
        data-account-code=""
        translate="no"
        icon={<Fingerprint aria-hidden="true" size={14} />}
        aria-label={text.copyCode(code)}
        onClick={() => void copy()}
      >
        <span {...part("code")} data-numeric="">
          <CodeHalves code={code} />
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
    case "blocked":
    case "banned":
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
    case "friend":
      return <UserCheck {...props} />;
    case "blocked":
      return <UserX {...props} />;
    case "inviteLink":
      return <Link2 {...props} />;
    case "sharedSpaces":
      return <UsersRound {...props} />;
    case "banned":
    case "bannedBefore":
      return <Ban {...props} />;
    case "removedBefore":
      return <History {...props} />;
  }
}

/** A hint's words; a name in it is user text, shown as typed. */
function hintWords(hint: AccountHint, text: IdentityText): ReactNode {
  const name = (value: string) => (
    <span {...part("hint-name")} data-user-text="" dir="auto">
      {value}
    </span>
  );
  switch (hint.kind) {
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
          {text.sharedSpaces(hint.more + 1)} {name(hint.first)}
          {hint.more > 0 && <span data-numeric=""> +{hint.more}</span>}
        </>
      );
    case "banned":
      return text.banned;
    case "bannedBefore":
      return text.bannedBefore;
    case "removedBefore":
      return text.removedBefore;
  }
}
