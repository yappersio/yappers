import { useEffect, useRef, useState } from "react";

import {
  scopedHistoryPolicy,
  scopedSetHistoryPolicy,
  type ScopedHistoryPolicy,
} from "../../bridge/scopedHistoryBridge";
import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";

import type { ScopedActionResult } from "./scopedSpaceActions";

/** `"all_retained"` toggles to `"from_grant"` and back. */
export function otherScopedHistoryPolicy(policy: ScopedHistoryPolicy): ScopedHistoryPolicy {
  return policy === "all_retained" ? "from_grant" : "all_retained";
}

/**
 * Sets the Space's history policy through the bridge (ADR 0055 plan slice
 * S35d, owner decision 55). Colocated here rather than in
 * `scopedSpaceSettingsActions.ts` -- that file is `scopedJoinBridge.ts`'s own
 * sibling for the join policy/link/request commands (S7b2c) and is out of
 * this slice's own file scope -- and this setting has nothing cached in the
 * query store to refetch afterward anyway, the same reasoning that file's
 * own doc gives for why reading the join policy stays local component state
 * instead of a store entry.
 */
export async function setScopedHistoryPolicyAction(
  spaceId: string,
  policy: ScopedHistoryPolicy,
): Promise<ScopedActionResult> {
  try {
    await scopedSetHistoryPolicy(spaceId, policy);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/**
 * The Space's history policy for new members (design-system 10.5, ADR 0055
 * plan slice S35d, owner decision 55): one switch, "New members see earlier
 * messages" (`all_retained`, the default), with its hint; busy while a
 * change round-trips, snapping back on a refusal shown in the reserved
 * line. The policy is read straight from the bridge into local state on
 * mount, guarded by a request generation so an answer for an earlier Space
 * never lands. Shown only to an account that may change it -- the owner, or
 * one holding `manage_space` (`set_history_policy`'s own standing in
 * `crates/hub-app/src/scoped_room/history.rs`) -- and renders nothing
 * otherwise.
 */
export function ScopedHistoryPolicyControls({
  spaceId,
  isOwner,
  permissions,
}: {
  spaceId: string;
  isOwner: boolean;
  /** The local account's own permissions in this Space. */
  permissions: readonly ScopedPermission[];
}) {
  const { messages } = useI18n();
  const [policy, setPolicy] = useState<ScopedHistoryPolicy | null>(null);
  const [loadErrorCode, setLoadErrorCode] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [saveErrorCode, setSaveErrorCode] = useState<string | null>(null);
  const generationRef = useRef(0);
  const canChange = isOwner || permissions.includes("manage_space");

  useEffect(() => {
    if (!canChange) return;
    const generation = generationRef.current + 1;
    generationRef.current = generation;
    setPolicy(null);
    setLoadErrorCode(null);
    void scopedHistoryPolicy(spaceId).then(
      (response) => {
        if (generationRef.current !== generation) return;
        setPolicy(response.policy);
      },
      (error: unknown) => {
        if (generationRef.current !== generation) return;
        setLoadErrorCode(commandErrorCode(error));
      },
    );
  }, [spaceId, canChange]);

  if (!canChange) return null;

  async function toggle() {
    if (policy === null || saving) return;
    const next = otherScopedHistoryPolicy(policy);
    const generation = generationRef.current;
    setSaving(true);
    setSaveErrorCode(null);
    const result = await setScopedHistoryPolicyAction(spaceId, next);
    if (generationRef.current !== generation) return;
    setSaving(false);
    if (!result.ok) {
      setSaveErrorCode(result.errorCode);
      return;
    }
    setPolicy(next);
  }

  const text = messages.scopedSpaces;

  return (
    <div data-scope="space-history" data-part="root" aria-label={text.historyPolicyHeading} role="group"
      className="hub-has-scope hub-scope-space-history hub-has-part hub-part-root"
    >
      {policy === null && loadErrorCode === null && (
        <div data-scope="space-history" data-part="loading" role="status" aria-label={text.historyPolicyLoading}
          className="hub-has-scope hub-scope-space-history hub-has-part hub-part-loading"
        >
          <HubSkeleton shape="line" width="long" />
        </div>
      )}
      {loadErrorCode !== null && (
        <p data-scope="space-history" data-part="message" role="alert"
          className="hub-has-scope hub-scope-space-history hub-has-part hub-part-message"
        >
          {text.errorMessage(loadErrorCode)}
        </p>
      )}
      {policy !== null && (
        <>
          <HubSwitch
            checked={policy === "all_retained"}
            busy={saving}
            label={text.historyPolicyLabel}
            description={text.historyPolicyHint}
            onCheckedChange={() => void toggle()}
          />
          <p
            data-scope="space-history"
            data-part="message"
            role={saveErrorCode !== null ? "alert" : undefined}
            className="hub-has-scope hub-scope-space-history hub-has-part hub-part-message"
          >
            {saveErrorCode !== null ? text.errorMessage(saveErrorCode) : null}
          </p>
        </>
      )}
    </div>
  );
}
