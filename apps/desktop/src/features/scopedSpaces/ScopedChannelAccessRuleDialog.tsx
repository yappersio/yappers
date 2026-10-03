import { useEffect, useMemo, useRef, useState } from "react";

import {
  SCOPED_CHANNEL_MODES,
  type ScopedChannelAccessGrant,
  type ScopedChannelGrantee,
  type ScopedChannelMode,
  type ScopedHistoryPolicy,
} from "../../bridge/scopedChannelAccessBridge";
import { scopedHistoryPolicy } from "../../bridge/scopedHistoryBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubFormDialog, type FormSubmitResult } from "../../shared/ui/overlay/HubFormDialog";
import { HubSelect } from "../../shared/ui/overlay/HubSelect";
import { HubCheckbox } from "../../shared/ui/primitive/HubCheckbox";
import { HubCombobox } from "../../shared/ui/primitive/HubCombobox";

import { grantScopedChannelAccessAction, revokeScopedChannelAccessAction } from "./scopedChannelAccessActions";
import { scopedGrantableOptions, scopedGranteeName } from "./scopedChannelAccessModel";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { useScopedNaming } from "./useScopedNaming";

/** One grantee the picker offers, by the label it shows. */
export interface GranteeChoice {
  label: string;
  grantee: ScopedChannelGrantee;
}

/**
 * The grantees still to add (pure), each by the name the access list uses;
 * a name two grantees share gets its kind after it, so every label picks
 * one grantee.
 */
export function granteeChoices(
  grants: readonly ScopedChannelAccessGrant[],
  members: readonly ScopedSpaceMember[],
  roles: readonly ScopedRoleSummary[],
  name: (grantee: ScopedChannelGrantee) => string,
  kindLabel: (grantee: ScopedChannelGrantee) => string,
): GranteeChoice[] {
  const options = scopedGrantableOptions(grants, members, roles);
  const names = options.map(name);
  return options.map((grantee, index) => {
    const label = names[index] ?? "";
    const shared = names.filter((other) => other === label).length > 1;
    return { label: shared ? `${label} (${kindLabel(grantee)})` : label, grantee };
  });
}

/** The rule the dialog edits, with its grantee's display name; `null` adds a rule. */
export interface ScopedChannelAccessEditTarget {
  grant: ScopedChannelAccessGrant;
  name: string;
}

/**
 * A channel's access rule in a dialog (design-system 10.6, ADR 0055 plan
 * slice S36c; owner 2026-10-03: the list holds only the rules, "Add rule"
 * and each rule's Edit open this). Adding asks who -- everyone, a role or a
 * member no live grant names yet, as a combobox -- the permission, and for a
 * member or a role "Can see earlier messages" (ADR 0055 plan slice S35d,
 * owner decision 55), checked by default when the Space's own history
 * policy keeps history (read when the dialog opens; checked while that read
 * is pending or fails). A grant to everyone has no such choice and sends no
 * explicit history. The combobox and the select carry no caption, only
 * their accessible names: their placeholder and value say what they are.
 *
 * Editing keeps the grantee and changes the permission or the history
 * choice the only way the backend allows, by revoking the grant and granting
 * again (`scopedGrantChannelAccess`). If the revocation lands but the new
 * grant is refused, the dialog says so and stays open as an add of the same
 * grantee, so Save grants again. The list changes only once the backend
 * confirms. The settings panel is keyed by channel, so nothing carries over.
 */
export function ScopedChannelAccessRuleDialog({
  open,
  onClose,
  spaceId,
  channelId,
  grants,
  members,
  roles,
  editing,
  portal = true,
}: {
  open: boolean;
  onClose(): void;
  spaceId: string;
  channelId: string;
  grants: readonly ScopedChannelAccessGrant[];
  members: readonly ScopedSpaceMember[];
  roles: readonly ScopedRoleSummary[];
  editing: ScopedChannelAccessEditTarget | null;
  /** `false`: a static specimen (markup tests), rendered in place. */
  portal?: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const admin = messages.spaceAdmin;
  const naming = useScopedNaming(null, members);
  const [granteeLabel, setGranteeLabel] = useState("");
  const [mode, setMode] = useState<ScopedChannelMode>(editing?.grant.mode ?? "read_write");
  const [historyAllRetained, setHistoryAllRetained] = useState(true);
  const [historyTouched, setHistoryTouched] = useState(false);
  const [granteeError, setGranteeError] = useState<string | null>(null);
  // The edited rule's grantee once its revocation landed and the new grant still has to.
  const [regrant, setRegrant] = useState<ScopedChannelGrantee | null>(null);
  const historyGenerationRef = useRef(0);
  const choices = useMemo(
    () =>
      granteeChoices(
        grants,
        members,
        roles,
        (grantee) => scopedGranteeName(grantee, members, roles, text, naming),
        (grantee) => admin.granteeKinds[grantee.kind],
      ),
    [admin, grants, members, naming, roles, text],
  );
  const fixed = regrant ?? editing?.grant.grantee ?? null;
  const selected = fixed ?? choices.find((choice) => choice.label === granteeLabel.trim())?.grantee;
  const showHistoryChoice = selected === undefined || selected.kind !== "everyone";

  useEffect(() => {
    if (!open) return;
    const generation = historyGenerationRef.current + 1;
    historyGenerationRef.current = generation;
    setHistoryAllRetained(true);
    void scopedHistoryPolicy(spaceId).then(
      (response) => {
        if (historyGenerationRef.current !== generation) return;
        setHistoryAllRetained(response.policy === "all_retained");
      },
      () => {
        if (historyGenerationRef.current !== generation) return;
        setHistoryAllRetained(true);
      },
    );
  }, [open, spaceId]);

  async function submit(): Promise<FormSubmitResult> {
    if (selected === undefined) {
      setGranteeError(text.addAccessGranteeRequired);
      return;
    }
    const history: ScopedHistoryPolicy | null =
      selected.kind === "everyone" ? null : historyAllRetained ? "all_retained" : "from_grant";
    if (editing !== null && regrant === null) {
      // Nothing to change: no revocation for a rule that stays the same.
      if (mode === editing.grant.mode && !historyTouched) {
        onClose();
        return;
      }
      const revoked = await revokeScopedChannelAccessAction(
        scopedSpaceQueryStore,
        spaceId,
        channelId,
        editing.grant.grantId,
      );
      if (!revoked.ok) return { ok: false, message: text.errorMessage(revoked.errorCode) };
    }
    const granted = await grantScopedChannelAccessAction(
      scopedSpaceQueryStore,
      spaceId,
      channelId,
      selected,
      mode,
      history,
    );
    if (!granted.ok) {
      if (editing === null) return { ok: false, message: text.errorMessage(granted.errorCode) };
      setRegrant(selected);
      return { ok: false, message: text.editAccessRegrantFailed(text.errorMessage(granted.errorCode)) };
    }
    onClose();
  }

  const title = fixed === null ? text.addAccessHeading : text.editAccessTitle(editing?.name ?? "");
  return (
    <HubFormDialog
      open={open}
      onClose={onClose}
      portal={portal}
      size="sm"
      title={title}
      submitLabel={editing === null ? text.addAccess : text.saveAccess}
      dirty={editing === null ? granteeLabel.trim() !== "" : mode !== editing.grant.mode || historyTouched}
      onSubmit={submit}
    >
      {fixed === null && (
        <>
          <HubCombobox
            options={choices.map((choice) => choice.label)}
            value={granteeLabel}
            triggerLabel={admin.granteeShowAll}
            placeholder={text.addAccessGranteePlaceholder}
            aria-label={text.addAccessGranteeLabel}
            aria-invalid={granteeError !== null || undefined}
            onDraftChange={(value) => {
              setGranteeLabel(value);
              if (granteeError !== null) setGranteeError(null);
            }}
            onValueChange={setGranteeLabel}
          />
          {granteeError !== null && (
            <p data-scope="space-channel-access" data-part="message" role="alert"
              className="hub-has-scope hub-scope-space-channel-access hub-has-part hub-part-message"
            >
              {granteeError}
            </p>
          )}
        </>
      )}
      <HubSelect
        label={text.addAccessModeLabel}
        labelVisibility="hidden"
        value={mode}
        placeholder={text.addAccessModeLabel}
        onValueChange={(value) => {
          const next = SCOPED_CHANNEL_MODES.find((candidate) => candidate === value);
          if (next !== undefined) setMode(next);
        }}
        options={SCOPED_CHANNEL_MODES.map((candidate) => ({
          value: candidate,
          label: text.channelModeLabel(candidate),
        }))}
      />
      {showHistoryChoice && (
        <HubCheckbox
          checked={historyAllRetained}
          label={text.addAccessHistoryLabel}
          onCheckedChange={(checked) => {
            setHistoryAllRetained(checked);
            setHistoryTouched(true);
          }}
        />
      )}
    </HubFormDialog>
  );
}
