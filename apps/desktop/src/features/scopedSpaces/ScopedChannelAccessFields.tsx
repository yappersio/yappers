import { Tags, UserRound } from "lucide-react";
import { useId } from "react";

import type { ScopedChannelGrantee } from "../../bridge/scopedChannelAccessBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";

import {
  SCOPED_CHANNEL_ACCESS_KINDS,
  scopedCreationGranteeOptions,
  scopedGranteeKey,
  scopedGranteeName,
  type ScopedChannelAccessKind,
} from "./scopedChannelAccessModel";

/**
 * The create-channel dialog's access fields (ADR 0055 plan slice S36c, owner
 * decisions 32 and 34): the three access choices as radios -- open, private,
 * announcement -- each with a one-line description, and, for a private or
 * announcement channel, the roles and members to pick as checkboxes: who may
 * read and write a private channel, who may write an announcement channel.
 * Presentational, so it renders without the dialog or the store: `kind` and
 * `chosen` are the dialog's own state, `members` and `roles` what the Space's
 * member and role entries hold, and `loading` true while either is still
 * loading with nothing to show.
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
  const idPrefix = useId();
  const text = messages.scopedSpaces;
  const options = scopedCreationGranteeOptions(members, roles);
  const chosenKeys = new Set(chosen.map(scopedGranteeKey));

  return (
    <>
      <fieldset className="scoped-channel-access-kinds" disabled={disabled}>
        <legend>{text.channelAccessLegend}</legend>
        {SCOPED_CHANNEL_ACCESS_KINDS.map((candidate) => {
          const hintId = `${idPrefix}-${candidate}-hint`;
          return (
            <label key={candidate} className="scoped-channel-access-kind">
              <input
                type="radio"
                name={`${idPrefix}-kind`}
                value={candidate}
                checked={kind === candidate}
                aria-describedby={hintId}
                onChange={() => onKindChange(candidate)}
              />
              <span className="scoped-channel-access-kind-label">
                {text.channelAccessLabel(candidate)}
              </span>
              <span id={hintId} className="scoped-channel-access-kind-hint">
                {text.channelAccessDescription(candidate)}
              </span>
            </label>
          );
        })}
      </fieldset>

      {kind !== "open" && (
        <fieldset className="scoped-channel-grantees" disabled={disabled}>
          <legend>{text.channelGranteesLegend(kind)}</legend>
          {loading && options.length === 0 ? (
            <p role="status">{text.channelGranteesLoading}</p>
          ) : options.length === 0 ? (
            <p className="scoped-channel-grantees-empty">{text.channelGranteesEmpty}</p>
          ) : (
            <ul>
              {options.map((grantee) => {
                const key = scopedGranteeKey(grantee);
                return (
                  <li key={key}>
                    <label className="scoped-channel-grantee-option">
                      <input
                        type="checkbox"
                        checked={chosenKeys.has(key)}
                        onChange={(event) => onToggle(grantee, event.target.checked)}
                      />
                      {grantee.kind === "role" ? (
                        <Tags aria-hidden="true" size={13} />
                      ) : (
                        <UserRound aria-hidden="true" size={13} />
                      )}
                      <span className="scoped-channel-grantee-name">
                        {scopedGranteeName(grantee, members, roles, text)}
                      </span>
                    </label>
                  </li>
                );
              })}
            </ul>
          )}
        </fieldset>
      )}
    </>
  );
}
