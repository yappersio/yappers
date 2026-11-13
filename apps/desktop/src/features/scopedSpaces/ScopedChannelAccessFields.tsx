import { Lock } from "lucide-react";
import { useMemo, useState } from "react";

import type { ScopedChannelGrantee } from "../../bridge/scopedChannelAccessBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";

import { scopedGranteeKey, scopedGranteeName } from "./scopedChannelAccessModel";
import { ScopedGranteeChips, ScopedGranteePicker } from "./ScopedGranteePicker";
import { useScopedNaming } from "./useScopedNaming";

/**
 * The create-channel dialog's access fields (design-system 10.7, owner
 * decision 32; plan slice F): "Private channel" as a switch and, while it is
 * on, the grantee checklist -- roles, then members -- naming who reads and
 * writes the channel beside its creator, the owner and the Admins, with its
 * loading and nothing-to-pick lines. An `announcement` channel (test round 1,
 * T29g) is read by every member, so it has no switch: its checklist, in the
 * settings section, names who writes it beside the same three. Presentational: the
 * dialog holds `isPrivate` and `chosen`; `members` and `roles` are what the
 * Space's entries hold, and `loading` is true while either still loads with
 * nothing to show.
 */
export function ScopedChannelAccessFields({
  spaceId,
  isPrivate,
  announcement,
  chosen,
  members,
  roles,
  loading,
  disabled,
  onPrivateChange,
  onToggle,
}: {
  spaceId: string;
  isPrivate: boolean;
  announcement: boolean;
  chosen: readonly ScopedChannelGrantee[];
  members: readonly ScopedSpaceMember[];
  roles: readonly ScopedRoleSummary[];
  loading: boolean;
  disabled: boolean;
  onPrivateChange(isPrivate: boolean): void;
  onToggle(grantee: ScopedChannelGrantee, checked: boolean): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const naming = useScopedNaming(null, members);
  const [labels, setLabels] = useState<ReadonlyMap<string, string>>(() => new Map());
  // Never offered: who is picked already, and the owner, the Admins and the creator, who read every
  // channel anyway.
  const exclude = useMemo(() => ({
    keys: new Set(chosen.map(scopedGranteeKey)),
    member: (member: ScopedSpaceMember) => member.isOwner || member.isAdmin || member.isLocal,
  }), [chosen]);

  return (
    <div data-scope="channel-access" data-part="root"
      className="hub-has-scope hub-scope-channel-access hub-has-part hub-part-root"
    >
      {!announcement && (
        <HubSwitch
          checked={isPrivate}
          disabled={disabled}
          onCheckedChange={onPrivateChange}
          label={
            <span data-scope="channel-access" data-part="private-label"
              className="hub-has-scope hub-scope-channel-access hub-has-part hub-part-private-label"
            >
              <Lock aria-hidden="true" size={14} />
              {text.privateChannel}
            </span>
          }
          description={messages.createForms.privateDescription}
        />
      )}

      {(isPrivate || announcement) && (
        <fieldset data-scope="channel-access" data-part="grantees"
          className="hub-has-scope hub-scope-channel-access hub-has-part hub-part-grantees">
          <legend data-scope="channel-access" data-part="legend"
            className="hub-has-scope hub-scope-channel-access hub-has-part hub-part-legend">
            {announcement ? messages.createForms.writersLegend : text.channelGranteesLegend}
          </legend>
          {announcement && (
            <p data-scope="channel-access" data-part="status" data-type="caption"
              className="hub-has-scope hub-scope-channel-access hub-has-part hub-part-status"
            >
              {messages.createForms.writersDescription}
            </p>
          )}
          <ScopedGranteeChips disabled={disabled}
            items={chosen.map((grantee) => ({ grantee, label: labels.get(scopedGranteeKey(grantee)) ?? scopedGranteeName(grantee, members, roles, text, naming) }))}
            onRemove={(grantee) => onToggle(grantee, false)} />
          {/* #52: search people and roles instead of listing every member. */}
          <ScopedGranteePicker spaceId={spaceId} roles={roles} disabled={disabled || loading}
            exclude={exclude} onPick={(picked) => {
              setLabels((current) => new Map(current).set(scopedGranteeKey(picked.grantee), picked.label));
              onToggle(picked.grantee, true);
            }} />
        </fieldset>
      )}
    </div>
  );
}
