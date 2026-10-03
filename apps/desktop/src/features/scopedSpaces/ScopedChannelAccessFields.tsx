import { Lock, Tags, UserRound } from "lucide-react";

import type { ScopedChannelGrantee } from "../../bridge/scopedChannelAccessBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubCheckbox, HubCheckboxGroup } from "../../shared/ui/primitive/HubCheckbox";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";

import {
  scopedCreationGranteeOptions,
  scopedGranteeKey,
  scopedGranteeName,
} from "./scopedChannelAccessModel";
import { useScopedNaming } from "./useScopedNaming";

/**
 * The create-channel dialog's access fields (design-system 10.7, owner
 * decision 32; plan slice F): "Private channel" as a switch and, while it is
 * on, the grantee checklist -- roles, then members -- naming who reads and
 * writes the channel beside its creator, the owner and the Admins, with its
 * loading and nothing-to-pick lines. An `announcement` channel (test round 1,
 * T29g) is read by every member, so it has no switch: its checklist, always
 * shown, names who writes it beside the same three. Presentational: the
 * dialog holds `isPrivate` and `chosen`; `members` and `roles` are what the
 * Space's entries hold, and `loading` is true while either still loads with
 * nothing to show.
 */
export function ScopedChannelAccessFields({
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
  const options = scopedCreationGranteeOptions(members, roles);
  const chosenKeys = new Set(chosen.map(scopedGranteeKey));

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
        <HubCheckboxGroup
          legend={announcement ? messages.createForms.writersLegend : text.channelGranteesLegend}
        >
          {announcement && (
            <p data-scope="channel-access" data-part="status" data-type="caption"
              className="hub-has-scope hub-scope-channel-access hub-has-part hub-part-status"
            >
              {messages.createForms.writersDescription}
            </p>
          )}
          {loading && options.length === 0 ? (
            <p data-scope="channel-access" data-part="status" data-type="caption" role="status"
              className="hub-has-scope hub-scope-channel-access hub-has-part hub-part-status"
            >
              {text.channelGranteesLoading}
            </p>
          ) : options.length === 0 ? (
            <p data-scope="channel-access" data-part="status" data-type="caption"
              className="hub-has-scope hub-scope-channel-access hub-has-part hub-part-status"
            >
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
                    <span data-scope="channel-access" data-part="grantee"
                      className={
                        "hub-has-scope " +
                        "hub-scope-channel-access " +
                        "hub-has-part " +
                        "hub-part-grantee"
                      }
                    >
                      <Icon aria-hidden="true" size={14} />
                      <span data-scope="channel-access" data-part="grantee-name"
                        className={
                          "hub-has-scope " +
                          "hub-scope-channel-access " +
                          "hub-has-part " +
                          "hub-part-grantee-name"
                        }
                      >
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
