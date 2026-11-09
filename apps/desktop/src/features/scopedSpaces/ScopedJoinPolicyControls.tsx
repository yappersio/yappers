import { useEffect, useRef, useState } from "react";

import { scopedJoinPolicy, type ScopedJoinPolicy } from "../../bridge/scopedJoinBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { useI18n } from "../../i18n/I18nProvider";
import { useHubMotion } from "../../shared/ui/motion/useHubMotion";
import { HubChoiceCards } from "../../shared/ui/primitive/HubChoiceCards";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";

import { ScopedJoinLinks } from "./ScopedJoinLinks";
import { setScopedJoinPolicyAction } from "./scopedSpaceSettingsActions";

const SCOPED_JOIN_POLICIES: readonly ScopedJoinPolicy[] = ["invite_only", "approval", "open"];

/**
 * Who can join (design-system 10.5, ADR 0055 plan slice S7b2c, owner
 * decision 23): the policy as choice cards (Invite only, Ask to join, Open)
 * with what each means, saved on choice with its error in the reserved
 * line; for Ask to join and Open, the Space's join links
 * (`ScopedJoinLinks`). The policy is read straight from the bridge into local state
 * (one scalar, read only while settings are open, with no invalidation
 * scope of its own), guarded by a request generation so an answer for an
 * earlier Space never lands. The invite dialog words its own code for the
 * policy (`ScopedInviteDialog`, test round T69); this is where it changes.
 */
export function ScopedJoinPolicyControls({ spaceId }: { spaceId: string }) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const admin = messages.spaceAdmin;
  // Stepped-motion looks read the travelling selection frame as a line stuttering down the cards.
  const instantSelection = useHubMotion().quantize !== null;
  const [policy, setPolicy] = useState<ScopedJoinPolicy | null>(null);
  const [loadErrorCode, setLoadErrorCode] = useState<string | null>(null);
  const [savingTo, setSavingTo] = useState<ScopedJoinPolicy | null>(null);
  const [saveErrorCode, setSaveErrorCode] = useState<string | null>(null);
  const generationRef = useRef(0);

  useEffect(() => {
    const generation = generationRef.current + 1;
    generationRef.current = generation;
    setPolicy(null);
    setLoadErrorCode(null);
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
  }

  if (loadErrorCode !== null) {
    return (
      <p data-scope="space-join-policy" data-part="error" role="alert"
        className="hub-has-scope hub-scope-space-join-policy hub-has-part hub-part-error"
      >
        {text.errorMessage(loadErrorCode)}
      </p>
    );
  }
  if (policy === null) {
    return (
      <div data-scope="space-join-policy" data-part="loading" role="status" aria-label={text.joinPolicyLoading}
        className="hub-has-scope hub-scope-space-join-policy hub-has-part hub-part-loading"
      >
        <HubSkeleton shape="rect" />
      </div>
    );
  }
  return (
    <div data-scope="space-join-policy" data-part="root"
      className="hub-has-scope hub-scope-space-join-policy hub-has-part hub-part-root"
    >
      <HubChoiceCards
        variant="compact"
        legend={text.joinPolicyHeading}
        instantSelection={instantSelection}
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
        <p data-scope="space-join-policy" data-part="note"
          className="hub-has-scope hub-scope-space-join-policy hub-has-part hub-part-note"
        >
          {text.joinLinkUnavailable}
        </p>
      ) : (
        <ScopedJoinLinks spaceId={spaceId} policy={policy} />
      )}
    </div>
  );
}
