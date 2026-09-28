import { Lock, Megaphone, Tags, UserRound, UsersRound } from "lucide-react";

import type { ScopedChannelGrantee } from "../../bridge/scopedChannelAccessBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubCheckbox, HubCheckboxGroup } from "../../shared/ui/primitive/HubCheckbox";
import { HubChoiceCards } from "../../shared/ui/primitive/HubChoiceCards";

import {
  SCOPED_CHANNEL_ACCESS_KINDS,
  scopedCreationGranteeOptions,
  scopedGranteeKey,
  scopedGranteeName,
  type ScopedChannelAccessKind,
} from "./scopedChannelAccessModel";
import { useScopedNaming } from "./useScopedNaming";

const KIND_ICON = { open: UsersRound, private: Lock, announcement: Megaphone } as const;

/**
 * The create-channel dialog's access fields (design-system 10.7, owner
 * decisions 32 and 34): Open, Private and Announcement as choice cards with
 * their descriptions and, for a private or announcement channel, the grantee
 * checklist -- roles, then members -- naming who reads and writes a private
 * channel, or who writes an announcement channel, with its loading and
 * nothing-to-pick lines. Presentational: the dialog holds `kind` and
 * `chosen`; `members` and `roles` are what the Space's entries hold, and
 * `loading` is true while either still loads with nothing to show.
 */
export function ScopedChannelAccessFields({
  kind,
  chosen,
  members,
  roles,
  loading,
  disabled,
  onKindChange,
  onToggle,
}: {
  kind: ScopedChannelAccessKind;
  chosen: readonly ScopedChannelGrantee[];
  members: readonly ScopedSpaceMember[];
  roles: readonly ScopedRoleSummary[];
  loading: boolean;
  disabled: boolean;
  onKindChange(kind: ScopedChannelAccessKind): void;
  onToggle(grantee: ScopedChannelGrantee, checked: boolean): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const naming = useScopedNaming(null, members);
  const options = scopedCreationGranteeOptions(members, roles);
  const chosenKeys = new Set(chosen.map(scopedGranteeKey));

  return (
    <div data-scope="channel-access" data-part="root">
      <HubChoiceCards
        variant="compact"
        legend={text.channelAccessLegend}
        value={kind}
        disabled={disabled}
        debounceMs={0}
        onValueChange={(value) => {
          const next = SCOPED_CHANNEL_ACCESS_KINDS.find((candidate) => candidate === value);
          if (next !== undefined) onKindChange(next);
        }}
        options={SCOPED_CHANNEL_ACCESS_KINDS.map((candidate) => {
          const Icon = KIND_ICON[candidate];
          return {
            value: candidate,
            label: text.channelAccessLabel(candidate),
            description: text.channelAccessDescription(candidate),
            preview: <Icon aria-hidden="true" size={20} />,
          };
        })}
      />

      {kind !== "open" && (
        <HubCheckboxGroup legend={text.channelGranteesLegend(kind)}>
          {loading && options.length === 0 ? (
            <p data-scope="channel-access" data-part="status" data-type="caption" role="status">
              {text.channelGranteesLoading}
            </p>
          ) : options.length === 0 ? (
            <p data-scope="channel-access" data-part="status" data-type="caption">
              {text.channelGranteesEmpty}
            </p>
          ) : (
            options.map((grantee) => {
              const key = scopedGranteeKey(grantee);
              const Icon = grantee.kind === "role" ? Tags : UserRound;
              return (
                <HubCheckbox
                  key={key}
                  data-grantee={key}
                  checked={chosenKeys.has(key)}
                  disabled={disabled}
                  onCheckedChange={(checked) => onToggle(grantee, checked)}
                  label={
                    <span data-scope="channel-access" data-part="grantee">
                      <Icon aria-hidden="true" size={14} />
                      <span data-scope="channel-access" data-part="grantee-name">
                        {scopedGranteeName(grantee, members, roles, text, naming)}
                      </span>
                    </span>
                  }
                />
              );
            })
          )}
        </HubCheckboxGroup>
      )}
    </div>
  );
}
