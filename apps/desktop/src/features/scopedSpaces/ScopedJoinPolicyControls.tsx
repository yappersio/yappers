import { Link2 } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { scopedJoinPolicy, type ScopedJoinPolicy } from "../../bridge/scopedJoinBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubChoiceCards } from "../../shared/ui/primitive/HubChoiceCards";
import { HubCopyField } from "../../shared/ui/primitive/HubCopyField";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";

import { SpaceInviteCode } from "./SpaceInviteCode";
import { createScopedJoinLinkAction, setScopedJoinPolicyAction } from "./scopedSpaceSettingsActions";

const SCOPED_JOIN_POLICIES: readonly ScopedJoinPolicy[] = ["invite_only", "approval", "open"];

/**
 * What the invite flow offers under a join policy (pure): the invite code
 * where the policy allows links; under Invite only, switching to links for
 * a reader who may change the policy, else who can.
 */
export function inviteLinkStep(policy: ScopedJoinPolicy, canManage: boolean): "link" | "switch" | "ask" {
  if (policy !== "invite_only") return "link";
  return canManage ? "switch" : "ask";
}

/**
 * Who can join (design-system 10.5, ADR 0055 plan slice S7b2c, owner
 * decision 23): the policy as choice cards (Invite only, Ask to join, Open)
 * with what each means, saved on choice with its error in the reserved
 * line; for Ask to join and Open, Create join link (busy) and the link in a
 * copy field. The policy is read straight from the bridge into local state
 * (one scalar, read only while settings are open, with no invalidation
 * scope of its own), guarded by a request generation so an answer for an
 * earlier Space never lands.
 *
 * The invite flow's variant (`"invite"`) shows no cards: the current policy
 * in words and the join link's short code (`SpaceInviteCode`, plan slice
 * FF1, with the long link as its fallback); under Invite only, for a holder
 * of `manage_space` (`canManage`), what Open means and one action that
 * switches to it, after which the code appears in the same place.
 */
export function ScopedJoinPolicyControls({
  spaceId,
  variant = "settings",
  canManage = true,
}: {
  spaceId: string;
  variant?: "settings" | "invite";
  /** The reader may change the policy (`manage_space`); settings show only to those who may. */
  canManage?: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const admin = messages.spaceAdmin;
  const [policy, setPolicy] = useState<ScopedJoinPolicy | null>(null);
  const [loadErrorCode, setLoadErrorCode] = useState<string | null>(null);
  const [savingTo, setSavingTo] = useState<ScopedJoinPolicy | null>(null);
  const [saveErrorCode, setSaveErrorCode] = useState<string | null>(null);
  const [joinLink, setJoinLink] = useState<string | null>(null);
  const [creatingLink, setCreatingLink] = useState(false);
  const [linkErrorCode, setLinkErrorCode] = useState<string | null>(null);
  const generationRef = useRef(0);

  useEffect(() => {
    const generation = generationRef.current + 1;
    generationRef.current = generation;
    setPolicy(null);
    setLoadErrorCode(null);
    setJoinLink(null);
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
    if (next === policy || savingTo !== null) return;
    const generation = generationRef.current;
    setSavingTo(next);
    setSaveErrorCode(null);
    const result = await setScopedJoinPolicyAction(spaceId, next);
    if (generationRef.current !== generation) return;
    setSavingTo(null);
    if (!result.ok) {
      setSaveErrorCode(result.errorCode);
      return;
    }
    setPolicy(next);
    setJoinLink(null);
  }

  // Invite only to Open in one action (the invite flow); the code follows.
  async function allowLinks() {
    if (savingTo !== null) return;
    const generation = generationRef.current;
    setSavingTo("open");
    setSaveErrorCode(null);
    const result = await setScopedJoinPolicyAction(spaceId, "open");
    if (generationRef.current !== generation) return;
    setSavingTo(null);
    if (!result.ok) {
      setSaveErrorCode(result.errorCode);
      return;
    }
    setPolicy("open");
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
  }

  if (loadErrorCode !== null) {
    return (
      <p data-scope="space-join-policy" data-part="error" role="alert">
        {text.errorMessage(loadErrorCode)}
      </p>
    );
  }
  if (policy === null) {
    return (
      <div data-scope="space-join-policy" data-part="loading" role="status" aria-label={text.joinPolicyLoading}>
        <HubSkeleton shape="rect" />
      </div>
    );
  }
  const link = (
    <div data-scope="space-join-policy" data-part="link">
      {joinLink === null ? (
        <HubButton type="button" variant="secondary" size="sm" busy={creatingLink} onClick={() => void createLink()}>
          <Link2 aria-hidden="true" size={14} />
          {creatingLink ? text.joinLinkCreating : text.joinLinkCreate}
        </HubButton>
      ) : (
        <HubCopyField
          value={joinLink}
          label={admin.joinLinkLabel}
          copyLabel={text.copyLink}
          copiedLabel={text.copied}
          failedLabel={text.copyFailed}
        />
      )}
      <p data-scope="space-join-policy" data-part="message" role={linkErrorCode !== null ? "alert" : undefined}>
        {linkErrorCode !== null ? text.errorMessage(linkErrorCode) : null}
      </p>
    </div>
  );

  if (variant === "invite") {
    const step = inviteLinkStep(policy, canManage);
    return (
      <div data-scope="space-join-policy" data-part="root" data-variant="invite">
        <p data-scope="space-join-policy" data-part="note">
          {admin.joinPolicyDescription(policy)}
        </p>
        {step === "link" ? (
          <SpaceInviteCode spaceId={spaceId} />
        ) : step === "switch" ? (
          <div data-scope="space-join-policy" data-part="switch">
            <p data-scope="space-join-policy" data-part="switch-detail">
              {admin.inviteSwitchToLinkDetail}
            </p>
            <HubButton
              type="button"
              variant="secondary"
              size="sm"
              busy={savingTo !== null}
              onClick={() => void allowLinks()}
            >
              <Link2 aria-hidden="true" size={14} />
              {savingTo !== null ? admin.inviteSwitchingToLink : admin.inviteSwitchToLink}
            </HubButton>
            <p
              data-scope="space-join-policy"
              data-part="message"
              role={saveErrorCode !== null ? "alert" : undefined}
            >
              {saveErrorCode !== null ? text.errorMessage(saveErrorCode) : null}
            </p>
          </div>
        ) : (
          <p data-scope="space-join-policy" data-part="note">
            {admin.inviteLinkNeedsManager}
          </p>
        )}
      </div>
    );
  }

  return (
    <div data-scope="space-join-policy" data-part="root">
      <HubChoiceCards
        variant="compact"
        legend={text.joinPolicyHeading}
        value={policy}
        debounceMs={0}
        disabled={savingTo !== null}
        message={saveErrorCode !== null ? text.errorMessage(saveErrorCode) : undefined}
        onValueChange={(value) => {
          const next = SCOPED_JOIN_POLICIES.find((candidate) => candidate === value);
          if (next !== undefined) void changePolicy(next);
        }}
        options={SCOPED_JOIN_POLICIES.map((candidate) => ({
          value: candidate,
          label: text.joinPolicyLabel(candidate),
          description: admin.joinPolicyDescription(candidate),
          busy: savingTo === candidate,
        }))}
      />
      {policy === "invite_only" ? (
        <p data-scope="space-join-policy" data-part="note">
          {text.joinLinkUnavailable}
        </p>
      ) : (
        link
      )}
    </div>
  );
}
