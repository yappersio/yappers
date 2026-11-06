import { useMemo, useState } from "react";

import {
  SCOPED_CHANNEL_OVERRIDABLE_PERMISSIONS,
  type ScopedChannelPermissionOverride,
  type ScopedPermission,
  type ScopedPermissionTarget,
} from "../../bridge/scopedChannelPermissionsBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubFormDialog, type FormSubmitResult } from "../../shared/ui/overlay/HubFormDialog";
import { HubSelect } from "../../shared/ui/overlay/HubSelect";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubSegmented } from "../../shared/ui/primitive/HubSegmented";

import {
  addableScopedTargets,
  choicesInheritAll,
  choicesOfOverride,
  overrideOfChoices,
  sameScopedPermissionChoices,
  scopedChoiceOffered,
  scopedPermissionTargetName,
  scopedPermissionTargetOfValue,
  scopedPermissionTargetValue,
  SCOPED_PERMISSION_CHOICES,
  type ScopedPermissionChoices,
} from "./scopedChannelPermissionsModel";
import type { ScopedActionResult } from "./scopedSpaceActions";

/** The rule the dialog edits, with its target's display name; `null` adds a rule. */
export interface ScopedChannelPermissionEditTarget {
  override: ScopedChannelPermissionOverride;
  name: string;
}

/**
 * A channel's or category's permission rule in a dialog (7f; the section's "Add rule" and
 * each rule's Edit open this, as `ScopedChannelAccessRuleDialog` does for
 * access). Adding asks for whom -- everyone or a role no rule names yet -- and
 * editing keeps the target. Each permission a channel overrides is a row with
 * three choices: Default (the Space's own answer), Allow and Deny. A rule is
 * the target's whole layer, so Save replaces it, and a rule whose rows are all
 * Default is the same as none. A permission the reader does not hold in the
 * channel can only be left at Default (`scopedChoiceOffered`): the backend
 * takes an override only with permissions its author holds there. The dialog
 * closes only once the backend confirms the write; a typed refusal shows in
 * its feedback line. The settings panel is keyed by channel, and the section
 * gives the dialog a fresh instance for every opening.
 */
export function ScopedChannelPermissionDialog({
  open,
  onClose,
  setOverride,
  overrides,
  roles,
  held,
  editing,
  portal = true,
}: {
  open: boolean;
  onClose(): void;
  /** Writes the target's whole layer; the channel's or the category's own write. */
  setOverride(
    target: ScopedPermissionTarget,
    allow: readonly ScopedPermission[],
    deny: readonly ScopedPermission[],
  ): Promise<ScopedActionResult>;
  overrides: readonly ScopedChannelPermissionOverride[];
  roles: readonly ScopedRoleSummary[];
  /** What the local account may do in the channel. */
  held: readonly ScopedPermission[];
  editing: ScopedChannelPermissionEditTarget | null;
  /** `false`: a static specimen (markup tests), rendered in place. */
  portal?: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const initial = useMemo(() => choicesOfOverride(editing?.override ?? null), [editing]);
  const [targetValue, setTargetValue] = useState("");
  const [choices, setChoices] = useState<ScopedPermissionChoices>(initial);
  const [targetError, setTargetError] = useState<string | null>(null);
  const targetOptions = useMemo(
    () =>
      addableScopedTargets(overrides, roles).map((target) => ({
        value: scopedPermissionTargetValue(target),
        label: scopedPermissionTargetName(target, roles, text),
      })),
    [overrides, roles, text],
  );

  async function submit(): Promise<FormSubmitResult> {
    const target = editing?.override.target ?? scopedPermissionTargetOfValue(targetValue, roles);
    if (target === undefined) {
      setTargetError(text.permissionRuleTargetRequired);
      return;
    }
    // Nothing to change: no write for a rule that stays the same.
    if (editing !== null && sameScopedPermissionChoices(choices, initial)) {
      onClose();
      return;
    }
    const { allow, deny } = overrideOfChoices(choices);
    const result = await setOverride(target, allow, deny);
    if (!result.ok) return { ok: false, message: text.errorMessage(result.errorCode) };
    onClose();
  }

  return (
    <HubFormDialog
      open={open}
      onClose={onClose}
      portal={portal}
      size="sm"
      title={
        editing === null ? text.addPermissionRuleHeading : text.editPermissionRuleTitle(editing.name)
      }
      submitLabel={editing === null ? text.addAccess : text.saveEdit}
      submitDisabled={editing === null && choicesInheritAll(choices)}
      dirty={
        editing === null
          ? targetValue !== "" || !choicesInheritAll(choices)
          : !sameScopedPermissionChoices(choices, initial)
      }
      onSubmit={submit}
    >
      {editing === null && (
        <>
          <HubSelect
            label={text.permissionRuleTargetLabel}
            labelVisibility="hidden"
            value={targetValue === "" ? null : targetValue}
            placeholder={text.addAccessGranteePlaceholder}
            invalid={targetError !== null}
            onValueChange={(value) => {
              setTargetValue(value);
              if (targetError !== null) setTargetError(null);
            }}
            options={targetOptions}
          />
          {targetError !== null && (
            <p data-scope="space-channel-permissions" data-part="message" role="alert"
              className="hub-has-scope hub-scope-space-channel-permissions hub-has-part hub-part-message"
            >
              {targetError}
            </p>
          )}
        </>
      )}
      {SCOPED_CHANNEL_OVERRIDABLE_PERMISSIONS.map((permission) => (
        <HubField key={permission} label={text.permissionLabel(permission)} messageLines={0}>
          <HubSegmented
            value={choices[permission]}
            options={SCOPED_PERMISSION_CHOICES.map((choice) => ({
              value: choice,
              label: text.permissionChoiceLabel(choice),
              disabled: !scopedChoiceOffered(permission, choice, held),
            }))}
            onValueChange={(value) => {
              const next = SCOPED_PERMISSION_CHOICES.find((candidate) => candidate === value);
              if (next !== undefined) {
                setChoices((current) => ({ ...current, [permission]: next }));
              }
            }}
          />
        </HubField>
      ))}
    </HubFormDialog>
  );
}
