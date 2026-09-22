import { Copy } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { scopedJoinPolicy, type ScopedJoinPolicy } from "../../bridge/scopedJoinBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";

import { createScopedJoinLinkAction, setScopedJoinPolicyAction } from "./scopedSpaceSettingsActions";

const SCOPED_JOIN_POLICIES: readonly ScopedJoinPolicy[] = ["invite_only", "approval", "open"];

/**
 * Join policy and the approval join link (ADR 0055 plan slice S7b2c, brief
 * item 3, owner decision 23). The current policy is fetched directly from
 * the bridge into local component state rather than through the shared
 * query store: it is single-scalar, read only while this owner-only panel
 * is open, and has no invalidation scope of its own to refetch on
 * (`scopedSpaceInvalidation.ts`'s `space` scope already covers channels and
 * members, not this) -- adding a sixth `ScopedQueryEntry` kind for one
 * on-demand scalar would ripple into every exhaustive switch over that
 * closed union for no shared benefit, the same reasoning
 * `scopedSpaceSettingsActions.ts`'s own doc gives.
 */
export function ScopedJoinPolicyControls({ spaceId }: { spaceId: string }) {
  const { messages } = useI18n();
  const [policy, setPolicy] = useState<ScopedJoinPolicy | null>(null);
  const [loadErrorCode, setLoadErrorCode] = useState<string | null>(null);
  const [savingPolicy, setSavingPolicy] = useState(false);
  const [saveErrorCode, setSaveErrorCode] = useState<string | null>(null);
  const [joinLink, setJoinLink] = useState<string | null>(null);
  const [creatingLink, setCreatingLink] = useState(false);
  const [linkErrorCode, setLinkErrorCode] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const generationRef = useRef(0);

  useEffect(() => {
    const generation = generationRef.current + 1;
    generationRef.current = generation;
    setPolicy(null);
    setLoadErrorCode(null);
    setJoinLink(null);
    setCopied(false);
    void scopedJoinPolicy(spaceId).then(
      (response) => {
        if (generationRef.current !== generation) return;
        setPolicy(response.policy);
      },
      (error: unknown) => {
        if (generationRef.current !== generation) return;
        setLoadErrorCode(commandErrorCode(error));
      },
    );
  }, [spaceId]);

  async function changePolicy(next: ScopedJoinPolicy) {
    if (next === policy || savingPolicy) return;
    const generation = generationRef.current;
    setSavingPolicy(true);
    setSaveErrorCode(null);
    const result = await setScopedJoinPolicyAction(spaceId, next);
    if (generationRef.current !== generation) return;
    setSavingPolicy(false);
    if (!result.ok) {
      setSaveErrorCode(result.errorCode);
      return;
    }
    setPolicy(next);
    setJoinLink(null);
    setCopied(false);
  }

  async function createLink() {
    if (creatingLink) return;
    const generation = generationRef.current;
    setCreatingLink(true);
    setLinkErrorCode(null);
    const result = await createScopedJoinLinkAction(spaceId);
    if (generationRef.current !== generation) return;
    setCreatingLink(false);
    if (!result.ok) {
      setLinkErrorCode(result.errorCode);
      return;
    }
    setJoinLink(result.linkText);
    setCopied(false);
  }

  async function copyLink() {
    if (joinLink === null) return;
    try {
      await navigator.clipboard.writeText(joinLink);
      setCopied(true);
    } catch {
      setCopied(false);
    }
  }

  return (
    <div className="scoped-join-policy-controls">
      <h3>{messages.scopedSpaces.joinPolicyHeading}</h3>
      {policy === null && loadErrorCode === null && (
        <p role="status">{messages.scopedSpaces.joinPolicyLoading}</p>
      )}
      {loadErrorCode !== null && (
        <p role="alert">{messages.scopedSpaces.errorMessage(loadErrorCode)}</p>
      )}
      {policy !== null && (
        <fieldset disabled={savingPolicy}>
          <legend className="hub-visually-hidden">{messages.scopedSpaces.joinPolicyHeading}</legend>
          {SCOPED_JOIN_POLICIES.map((candidate) => (
            <label key={candidate} className="scoped-join-policy-option">
              <input
                type="radio"
                name={`scoped-join-policy-${spaceId}`}
                checked={policy === candidate}
                onChange={() => void changePolicy(candidate)}
              />
              {messages.scopedSpaces.joinPolicyLabel(candidate)}
            </label>
          ))}
        </fieldset>
      )}
      {saveErrorCode !== null && (
        <p role="alert">{messages.scopedSpaces.errorMessage(saveErrorCode)}</p>
      )}

      {policy !== null && policy !== "invite_only" && (
        <div className="scoped-join-link-section">
          <HubButton type="button" variant="secondary" size="compact" busy={creatingLink} onClick={() => void createLink()}>
            {creatingLink ? messages.scopedSpaces.joinLinkCreating : messages.scopedSpaces.joinLinkCreate}
          </HubButton>
          {linkErrorCode !== null && (
            <p role="alert">{messages.scopedSpaces.errorMessage(linkErrorCode)}</p>
          )}
          {joinLink !== null && (
            <div className="scoped-join-link-created" role="status">
              <p className="scoped-invite-link-text">{joinLink}</p>
              <HubButton type="button" variant="quiet" size="compact" onClick={() => void copyLink()}>
                <Copy aria-hidden="true" size={13} />
                {copied ? messages.scopedSpaces.copied : messages.scopedSpaces.copyLink}
              </HubButton>
            </div>
          )}
        </div>
      )}
      {policy === "invite_only" && (
        <p className="scoped-join-link-unavailable">{messages.scopedSpaces.joinLinkUnavailable}</p>
      )}
    </div>
  );
}
