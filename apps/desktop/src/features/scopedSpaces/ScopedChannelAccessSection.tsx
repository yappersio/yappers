import { Globe, Tags, UserRound } from "lucide-react";
import { useState } from "react";

import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";

import { ScopedChannelAccessAddForm } from "./ScopedChannelAccessAddForm";
import {
  ScopedChannelAccessRevokeDialog,
  type ScopedChannelAccessRevokeTarget,
} from "./ScopedChannelAccessRevokeDialog";
import {
  orderedScopedChannelGrants,
  scopedChannelGrantsPrivate,
  scopedGranteeName,
} from "./scopedChannelAccessModel";
import { fetchScopedChannelAccess } from "./scopedSpaceQueries";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "./scopedSpaceQueryStore";
import { scopedListPhase } from "./scopedSpaceViewModel";

/**
 * A channel's "Access" section (ADR 0055 plan slice S36c, owner decisions 32
 * and 34), shown in channel settings to an account holding
 * `manage_channels`: whether the channel is private, every live grant --
 * everyone, then roles, then members -- with its mode and a "Remove" behind
 * `ScopedChannelAccessRevokeDialog`'s confirmation naming the grantee, and
 * `ScopedChannelAccessAddForm` to add one. `entry` is the channel's access
 * entry, which `ScopedSpacesRoute` fetches while channel settings are open
 * and every `spaceChannel` invalidation of the channel refetches; `members`
 * and `roles` name the grantees.
 */
export function ScopedChannelAccessSection({
  spaceId,
  channelId,
  entry,
  members,
  roles,
}: {
  spaceId: string;
  channelId: string;
  entry: ScopedQueryEntry | null;
  members: readonly ScopedSpaceMember[];
  roles: readonly ScopedRoleSummary[];
}) {
  const { messages } = useI18n();
  const [revokeTarget, setRevokeTarget] = useState<ScopedChannelAccessRevokeTarget | null>(null);
  const data = entry?.kind === "channelAccess" ? entry : null;
  const grants = data?.grants ?? [];
  const phase = scopedListPhase(entry, grants.length);
  const text = messages.scopedSpaces;

  return (
    <section className="scoped-settings-section scoped-channel-access-section">
      <h3>{text.channelAccessHeading}</h3>

      {phase === "loading" && <p role="status">{text.channelAccessLoading}</p>}

      {phase === "error" && (
        <div className="scoped-roles-error" role="alert">
          <p>{text.errorMessage(entry?.errorCode ?? null)}</p>
          <HubButton
            type="button"
            variant="quiet"
            size="compact"
            onClick={() => void fetchScopedChannelAccess(scopedSpaceQueryStore, spaceId, channelId)}
          >
            {text.retry}
          </HubButton>
        </div>
      )}

      {phase === "ready" && data?.status === "error" && (
        <p className="scoped-roles-error" role="alert">
          {text.errorMessage(data.errorCode)}
        </p>
      )}

      {(phase === "ready" || phase === "empty") && (
        <>
          <p className="scoped-channel-access-note">
            {scopedChannelGrantsPrivate(grants)
              ? text.channelAccessPrivateNote
              : text.channelAccessOpenNote}
          </p>
          <ul className="scoped-channel-access-list">
            {orderedScopedChannelGrants(grants).map((grant) => {
              const name = scopedGranteeName(grant.grantee, members, roles, text);
              return (
                <li key={grant.grantId}>
                  <span className="scoped-channel-access-grantee">
                    {grant.grantee.kind === "everyone" ? (
                      <Globe aria-hidden="true" size={13} />
                    ) : grant.grantee.kind === "role" ? (
                      <Tags aria-hidden="true" size={13} />
                    ) : (
                      <UserRound aria-hidden="true" size={13} />
                    )}
                    <span className="scoped-channel-access-grantee-name">{name}</span>
                  </span>
                  <span className="scoped-channel-access-mode" data-mode={grant.mode}>
                    {text.channelModeLabel(grant.mode)}
                  </span>
                  <HubButton
                    type="button"
                    variant="danger"
                    size="compact"
                    aria-label={text.revokeAccessLabel(name)}
                    onClick={() => setRevokeTarget({ grantId: grant.grantId, name })}
                  >
                    {text.revokeAccess}
                  </HubButton>
                </li>
              );
            })}
          </ul>
          <p className="scoped-channel-access-hint">{text.channelAccessModeHint}</p>
          <ScopedChannelAccessAddForm
            spaceId={spaceId}
            channelId={channelId}
            grants={grants}
            members={members}
            roles={roles}
          />
        </>
      )}

      <ScopedChannelAccessRevokeDialog
        spaceId={spaceId}
        channelId={channelId}
        target={revokeTarget}
        onClose={() => setRevokeTarget(null)}
      />
    </section>
  );
}
