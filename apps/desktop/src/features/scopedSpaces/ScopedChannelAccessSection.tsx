import { Globe, Lock, Tags, UserRound } from "lucide-react";

import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { userTextLang } from "../../shared/theme/userTextLang";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";

import { ScopedChannelAccessAddForm } from "./ScopedChannelAccessAddForm";
import { useScopedRevokeAccess } from "./ScopedChannelAccessRevokeDialog";
import { orderedScopedChannelGrants, scopedChannelGrantsPrivate, scopedGranteeName } from "./scopedChannelAccessModel";
import { fetchScopedChannelAccess } from "./scopedSpaceQueries";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "./scopedSpaceQueryStore";
import { scopedListPhase } from "./scopedSpaceViewModel";
import { useScopedNaming } from "./useScopedNaming";

/**
 * A channel's Access section (design-system 10.6, ADR 0055 plan slice S36c,
 * owner decisions 32 and 34), for an account holding `manage_channels`:
 * whether the channel is open or private, every live grant -- everyone,
 * then roles, then members -- with its mode and a danger Remove behind the
 * confirmation naming the grantee (`useScopedRevokeAccess`), the mode hint,
 * and `ScopedChannelAccessAddForm`. `entry` is the channel's access entry,
 * which every `spaceChannel` invalidation of the channel refetches; a
 * failed refresh keeps the list with its error line.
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
  const text = messages.scopedSpaces;
  const naming = useScopedNaming(null, members);
  const revoke = useScopedRevokeAccess(spaceId, channelId);
  const data = entry?.kind === "channelAccess" ? entry : null;
  const grants = data?.grants ?? [];
  const phase = scopedListPhase(entry, grants.length);
  const isPrivate = scopedChannelGrantsPrivate(grants);

  return (
    <section data-scope="space-channel-access" data-part="root" aria-label={text.channelAccessHeading}>
      <h3 data-scope="space-channel-access" data-part="title">
        {text.channelAccessHeading}
      </h3>

      {phase === "loading" && (
        <div data-scope="space-channel-access" data-part="loading" role="status" aria-label={text.channelAccessLoading}>
          <HubSkeleton shape="line" width="long" />
          <HubSkeleton shape="line" width="medium" />
        </div>
      )}

      {phase === "error" && (
        <HubEmptyState
          kind="error"
          description={text.errorMessage(entry?.errorCode ?? null)}
          actions={
            <HubButton
              type="button"
              variant="secondary"
              size="sm"
              onClick={() => void fetchScopedChannelAccess(scopedSpaceQueryStore, spaceId, channelId)}
            >
              {text.retry}
            </HubButton>
          }
        />
      )}

      {phase === "ready" && data?.status === "error" && (
        <p data-scope="space-channel-access" data-part="message" role="alert">
          {text.errorMessage(data.errorCode)}
        </p>
      )}

      {(phase === "ready" || phase === "empty") && (
        <>
          <p data-scope="space-channel-access" data-part="note" data-private={isPrivate ? "" : undefined}>
            {isPrivate ? <Lock aria-hidden="true" size={14} /> : <Globe aria-hidden="true" size={14} />}
            {isPrivate ? text.channelAccessPrivateNote : text.channelAccessOpenNote}
          </p>
          <ul data-scope="space-channel-access" data-part="list">
            {orderedScopedChannelGrants(grants).map((grant) => {
              const name = scopedGranteeName(grant.grantee, members, roles, text, naming);
              return (
                <li key={grant.grantId} data-scope="space-channel-access" data-part="row" data-kind={grant.grantee.kind}>
                  <span data-scope="space-channel-access" data-part="grantee">
                    {grant.grantee.kind === "everyone" ? (
                      <Globe aria-hidden="true" size={14} />
                    ) : grant.grantee.kind === "role" ? (
                      <Tags aria-hidden="true" size={14} />
                    ) : (
                      <UserRound aria-hidden="true" size={14} />
                    )}
                    <span lang={userTextLang(name)}>{name}</span>
                  </span>
                  <span data-scope="space-channel-access" data-part="mode" data-mode={grant.mode}>
                    {text.channelModeLabel(grant.mode)}
                  </span>
                  <HubButton
                    type="button"
                    variant="danger"
                    size="sm"
                    aria-label={text.revokeAccessLabel(name)}
                    onClick={() => revoke({ grantId: grant.grantId, name })}
                  >
                    {text.revokeAccess}
                  </HubButton>
                </li>
              );
            })}
          </ul>
          <p data-scope="space-channel-access" data-part="hint">
            {text.channelAccessModeHint}
          </p>
          <ScopedChannelAccessAddForm
            spaceId={spaceId}
            channelId={channelId}
            grants={grants}
            members={members}
            roles={roles}
          />
        </>
      )}
    </section>
  );
}
