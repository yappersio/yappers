import { ShieldCheck } from "lucide-react";
import { useEffect, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { SuccessIcon } from "../../shared/ui/icons/HubIcons";
import { recentPress } from "../../shared/ui/motion/morphOrigin";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubInfoTip } from "../../shared/ui/primitive/HubInfoTip";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";
import {
  loadFriendSafety,
  markFriendSafetyVerified,
  useFriendSafety,
} from "./friendSafetyStore";
import "./friendSafety.css";

/**
 * The two rows both phones show, with the comparison and the person's answers. A mismatch stays a
 * warning only: nothing is removed or unmarked automatically.
 */
function SafetyWordRow({
  label,
  words,
  side,
}: {
  label: string;
  words: readonly string[];
  side: "own" | "peer";
}) {
  return (
    <section
      data-scope="friend-safety"
      data-part="row"
      data-side={side}
      className="hub-has-scope hub-scope-friend-safety hub-has-part hub-part-row"
    >
      <h4 data-type="section-label">{label}</h4>
      <ol
        data-scope="friend-safety"
        data-part="words"
        lang="en"
        aria-label={label}
        className="hub-has-scope hub-scope-friend-safety hub-has-part hub-part-words"
      >
        {words.map((word, index) => (
          <li
            key={`${index}-${word}`}
            data-scope="friend-safety"
            data-part="word"
            className="hub-has-scope hub-scope-friend-safety hub-has-part hub-part-word"
          >
            <span data-type="caption" aria-hidden="true">{index + 1}</span>
            <span data-type="space-title">{word}</span>
          </li>
        ))}
      </ol>
    </section>
  );
}

export function FriendSafetyWordsContent({
  name,
  ownWords,
  peerWords,
  verified,
  mismatch,
  busy,
  failed,
  failure,
  onMatch,
  onMismatch,
  onRemove,
  onClose,
}: {
  name: string;
  ownWords: readonly string[] | null;
  peerWords: readonly string[] | null;
  verified: boolean;
  mismatch: boolean;
  busy: boolean;
  failed: boolean;
  failure: string | null;
  onMatch(): void;
  onMismatch(): void;
  onRemove(): void;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.friendSafety;
  const ready = ownWords !== null && peerWords !== null;
  return (
    <div
      data-scope="friend-safety"
      data-part="content"
      data-state={mismatch ? "mismatch" : verified ? "verified" : "words"}
      className="hub-has-scope hub-scope-friend-safety hub-has-part hub-part-content"
    >
      {!ready ? (
        failed ? (
          <p data-scope="friend-safety" data-part="error" role="alert"
            className="hub-has-scope hub-scope-friend-safety hub-has-part hub-part-error">
            {text.loadFailed}
          </p>
        ) : (
          <HubLoading size="inline" label={text.loading} />
        )
      ) : (
        <>
          <div
            data-scope="friend-safety"
            data-part="rows"
            className="hub-has-scope hub-scope-friend-safety hub-has-part hub-part-rows"
          >
            <SafetyWordRow label={text.yourWords} words={ownWords} side="own" />
            <SafetyWordRow label={text.friendWords(name)} words={peerWords} side="peer" />
          </div>
          <p
            data-scope="friend-safety"
            data-part="intro"
            data-type="body"
            className="hub-has-scope hub-scope-friend-safety hub-has-part hub-part-intro"
          >
            {text.intro(name)}
          </p>
        </>
      )}
      {mismatch && (
        <section
          data-scope="friend-safety"
          data-part="warning"
          data-tone="danger"
          role="alert"
          className="hub-has-scope hub-scope-friend-safety hub-has-part hub-part-warning"
        >
          <strong data-type="body">{text.mismatchTitle}</strong>
          <p data-type="caption">{text.mismatchBody}</p>
        </section>
      )}
      {!mismatch && verified && (
        <p
          data-scope="friend-safety"
          data-part="verified-note"
          role="status"
          className="hub-has-scope hub-scope-friend-safety hub-has-part hub-part-verified-note"
        >
          <SuccessIcon aria-hidden="true" size={16} />
          <span>{text.verifiedBody}</span>
        </p>
      )}
      {failure !== null && (
        <p
          data-scope="friend-safety"
          data-part="error"
          role="alert"
          className="hub-has-scope hub-scope-friend-safety hub-has-part hub-part-error"
        >
          {failure}
        </p>
      )}
      <div
        data-scope="friend-safety"
        data-part="actions"
        className="hub-has-scope hub-scope-friend-safety hub-has-part hub-part-actions"
      >
        {mismatch || !ready ? (
          <HubButton type="button" variant="primary" size="sm" data-friend-safety-close=""
            onClick={onClose}>
            {text.close}
          </HubButton>
        ) : verified ? (
          <>
            <HubButton type="button" variant="secondary" size="sm" disabled={busy}
              data-friend-safety-remove="" onClick={onRemove}>
              {text.removeVerification}
            </HubButton>
            <HubButton type="button" variant="primary" size="sm" data-friend-safety-close=""
              onClick={onClose}>
              {text.close}
            </HubButton>
          </>
        ) : (
          <>
            <HubButton type="button" variant="secondary" size="sm" disabled={busy}
              data-friend-safety-mismatch="" onClick={onMismatch}>
              {text.mismatch}
            </HubButton>
            <HubButton type="button" variant="primary" size="sm" state={Boolean(busy) ? "busy" : "idle"}
              data-friend-safety-match="" onClick={onMatch}>
              {text.match}
            </HubButton>
          </>
        )}
      </div>
    </div>
  );
}

/** The dialog around the words; the words load once and stay while it is open. */
export function FriendSafetyWordsDialog({
  open,
  accountId,
  peerAccountId,
  name,
  morphFrom,
  onClose,
}: {
  open: boolean;
  accountId: string;
  peerAccountId: string;
  name: string;
  morphFrom: HTMLElement | DOMRect | null;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.friendSafety;
  const { mark, failed } = useFriendSafety(accountId, peerAccountId);
  const [mismatch, setMismatch] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    setMismatch(false);
    setFailure(null);
    void loadFriendSafety(accountId, peerAccountId);
  }, [open, accountId, peerAccountId]);

  if (!open) return null;

  async function answer(verified: boolean) {
    setBusy(true);
    setFailure(null);
    try {
      await markFriendSafetyVerified(accountId, peerAccountId, verified);
    } catch {
      setFailure(text.saveFailed);
    } finally {
      setBusy(false);
    }
  }

  return (
    <HubDialog
      open
      onClose={onClose}
      size="sm"
      morphFrom={morphFrom}
      title={text.title}
      closeLabel={messages.common.close}
    >
      <FriendSafetyWordsContent
        name={name}
        ownWords={mark?.ownWords ?? null}
        peerWords={mark?.peerWords ?? null}
        verified={mark?.verified === true}
        mismatch={mismatch}
        busy={busy}
        failed={failed}
        failure={failure}
        onMatch={() => void answer(true)}
        onMismatch={() => setMismatch(true)}
        onRemove={() => void answer(false)}
        onClose={onClose}
      />
    </HubDialog>
  );
}

/** A friend's profile entry: the verify action and its (?) tip, with the dialog. */
export function FriendSafetyEntry({
  accountId,
  peerAccountId,
  name,
  friend,
}: {
  accountId: string;
  peerAccountId: string;
  name: string;
  friend: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.friendSafety;
  const [open, setOpen] = useState(false);
  const [origin, setOrigin] = useState<DOMRect | null>(null);
  if (!friend) return null;
  return (
    <div
      data-scope="friend-safety"
      data-part="entry"
      className="hub-has-scope hub-scope-friend-safety hub-has-part hub-part-entry"
    >
      <HubButton
        type="button"
        variant="ghost"
        size="sm"
        icon={<ShieldCheck aria-hidden="true" size={16} />}
        data-friend-safety-verify=""
        onClick={() => {
          setOrigin(recentPress()?.getBoundingClientRect() ?? null);
          setOpen(true);
        }}
      >
        {text.verify}
      </HubButton>
      <HubInfoTip label={text.tipLabel}>{text.tip(name)}</HubInfoTip>
      <FriendSafetyWordsDialog
        open={open}
        accountId={accountId}
        peerAccountId={peerAccountId}
        name={name}
        morphFrom={origin}
        onClose={() => setOpen(false)}
      />
    </div>
  );
}

/** The "Verified" check chip in a friend's relationship chip row. */
export function VerifiedFriendTag({
  accountId,
  peerAccountId,
  friend,
}: {
  accountId: string;
  peerAccountId: string;
  friend: boolean;
}) {
  const { messages } = useI18n();
  const { mark } = useFriendSafety(accountId, peerAccountId);
  if (!friend || mark?.verified !== true) return null;
  return (
    <li
      data-kind="verified-friend"
      data-tone="trusted"
      data-friend-safety-verified=""
      className="hub-has-scope hub-scope-account-identity hub-has-part hub-part-hint"
    >
      <SuccessIcon aria-hidden="true" size={13} />
      <span className="hub-has-scope hub-scope-account-identity hub-has-part hub-part-hint-text">
        {messages.friendSafety.verified}
      </span>
    </li>
  );
}
