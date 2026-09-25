import { useEffect, useRef, useState } from "react";

import {
  scopedHistoryPolicy,
  scopedSetHistoryPolicy,
  type ScopedHistoryPolicy,
} from "../../bridge/scopedHistoryBridge";
import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { useI18n } from "../../i18n/I18nProvider";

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
 * The Space's history policy for new members (ADR 0055 plan slice S35d,
 * owner decision 55): a single toggle, "New members see earlier messages",
 * on (`all_retained`) by default. Modelled on `ScopedJoinPolicyControls.tsx`:
 * the current policy is fetched directly from the bridge into local state on
 * mount, guarded by a request generation so a stale response from a
 * previous `spaceId` can never land. Shown only to an account that may
 * change it -- the owner, or one holding `manage_space` -- matching
 * `set_history_policy`'s own standing
 * (`crates/hub-app/src/scoped_room/history.rs`); renders nothing otherwise,
 * so `ScopedSpaceSettingsPanel.tsx` can render this unconditionally rather
 * than repeating that check itself.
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
    <section className="scoped-settings-section scoped-history-policy-controls">
      <h3>{text.historyPolicyHeading}</h3>
      {policy === null && loadErrorCode === null && (
        <p role="status">{text.historyPolicyLoading}</p>
      )}
      {loadErrorCode !== null && <p role="alert">{text.errorMessage(loadErrorCode)}</p>}
      {policy !== null && (
        <>
          <label className="scoped-member-role-option">
            <input
              type="checkbox"
              checked={policy === "all_retained"}
              disabled={saving}
              onChange={() => void toggle()}
            />
            {text.historyPolicyLabel}
          </label>
          <p className="scoped-channel-access-hint">{text.historyPolicyHint}</p>
        </>
      )}
      {saveErrorCode !== null && <p role="alert">{text.errorMessage(saveErrorCode)}</p>}
    </section>
  );
}
