import { Globe, Lock, Pencil, Plus, Tags, Trash2, UserRound } from "lucide-react";
import { useMemo, useState } from "react";

import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { userTextLang } from "../../shared/theme/userTextLang";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";

import {
  granteeChoices,
  ScopedChannelAccessRuleDialog,
  type ScopedChannelAccessEditTarget,
} from "./ScopedChannelAccessRuleDialog";
import { useScopedRevokeAccess } from "./ScopedChannelAccessRevokeDialog";
import {
  orderedScopedChannelGrants,
  scopedChannelGrantsPrivate,
  scopedGranteeName,
} from "./scopedChannelAccessModel";
import { fetchScopedChannelAccess } from "./scopedSpaceQueries";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "./scopedSpaceQueryStore";
import { scopedListPhase } from "./scopedSpaceViewModel";
import { useScopedNaming } from "./useScopedNaming";

/**
 * A channel's Access section (design-system 10.6, ADR 0055 plan slice S36c,
 * owner decisions 32 and 34), for an account holding `manage_channels`:
 * whether the channel is open or private, every live grant -- everyone,
 * then roles, then members -- with its mode, Edit, and a danger Remove behind
 * the confirmation naming the grantee (`useScopedRevokeAccess`), then "Add
 * rule". Adding and editing happen in `ScopedChannelAccessRuleDialog`, so the
 * section grows only by its rules (owner 2026-10-03). `entry` is the channel's access entry,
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
  const admin = messages.spaceAdmin;
  const canAdd = useMemo(
    () =>
      granteeChoices(
        grants,
        members,
        roles,
        (grantee) => scopedGranteeName(grantee, members, roles, text, naming),
        (grantee) => admin.granteeKinds[grantee.kind],
      ).length > 0,
    [admin, grants, members, naming, roles, text],
  );
  // The dialog's rule (null: a new one), and a fresh dialog for every opening.
  const [dialog, setDialog] = useState<{ editing: ScopedChannelAccessEditTarget | null; serial: number } | null>(
    null,
  );
  const [dialogOpen, setDialogOpen] = useState(false);
  const openDialog = (editing: ScopedChannelAccessEditTarget | null) => {
    setDialog((current) => ({ editing, serial: (current?.serial ?? 0) + 1 }));
    setDialogOpen(true);
  };

  return (
    <section data-scope="space-channel-access" data-part="root" aria-label={text.channelAccessHeading}
      className="hub-empty-body hub-has-scope hub-scope-space-channel-access hub-has-part hub-part-root"
    >
      <h3 data-scope="space-channel-access" data-part="title"
        className="hub-has-scope hub-scope-space-channel-access hub-has-part hub-part-title"
      >
        {text.channelAccessHeading}
      </h3>

      {phase === "loading" && (
        <div data-scope="space-channel-access" data-part="loading" role="status" aria-label={text.channelAccessLoading}
          className="hub-has-scope hub-scope-space-channel-access hub-has-part hub-part-loading"
        >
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
        <p data-scope="space-channel-access" data-part="message" role="alert"
          className="hub-has-scope hub-scope-space-channel-access hub-has-part hub-part-message"
        >
          {text.errorMessage(data.errorCode)}
        </p>
      )}

      {(phase === "ready" || phase === "empty") && (
        <>
          <p data-scope="space-channel-access" data-part="note" data-private={isPrivate ? "" : undefined}
            className="hub-has-scope hub-scope-space-channel-access hub-has-part hub-part-note"
          >
            {isPrivate ? <Lock aria-hidden="true" size={14} /> : <Globe aria-hidden="true" size={14} />}
            {isPrivate ? text.channelAccessPrivateNote : text.channelAccessOpenNote}
          </p>
          <ul data-scope="space-channel-access" data-part="list"
            className="hub-has-scope hub-scope-space-channel-access hub-has-part hub-part-list"
          >
            {orderedScopedChannelGrants(grants).map((grant) => {
              const name = scopedGranteeName(grant.grantee, members, roles, text, naming);
              return (
                <li key={grant.grantId} data-scope="space-channel-access" data-part="row" data-kind={grant.grantee.kind}
                  className="hub-has-scope hub-scope-space-channel-access hub-has-part hub-part-row"
                >
                  <span data-scope="space-channel-access" data-part="grantee"
                    className={
                      "hub-has-scope " +
                      "hub-scope-space-channel-access " +
                      "hub-has-part " +
                      "hub-part-grantee"
                    }
                  >
                    {grant.grantee.kind === "everyone" ? (
                      <Globe aria-hidden="true" size={14} />
                    ) : grant.grantee.kind === "role" ? (
                      <Tags aria-hidden="true" size={14} />
                    ) : (
                      <UserRound aria-hidden="true" size={14} />
                    )}
                    <span lang={userTextLang(name)}>{name}</span>
                  </span>
                  <span data-scope="space-channel-access" data-part="mode" data-mode={grant.mode}
                    className={
                      "hub-has-scope " +
                      "hub-scope-space-channel-access " +
                      "hub-has-part " +
                      "hub-part-mode"
                    }
                  >
                    {text.channelModeLabel(grant.mode)}
                  </span>
                  <HubIconButton
                    size="sm"
                    label={text.editAccessLabel(name)}
                    aria-haspopup="dialog"
                    icon={<Pencil aria-hidden="true" size={14} />}
                    onClick={() => openDialog({ grant, name })}
                  />
                  <HubIconButton
                    size="sm"
                    tone="danger"
                    label={text.revokeAccessLabel(name)}
                    icon={<Trash2 aria-hidden="true" size={14} />}
                    onClick={() => revoke({ grantId: grant.grantId, name })}
                  />
                </li>
              );
            })}
          </ul>
          {canAdd ? (
            <HubButton
              type="button"
              variant="secondary"
              size="sm"
              icon={<Plus aria-hidden="true" size={14} />}
              aria-haspopup="dialog"
              onClick={() => openDialog(null)}
            >
              {text.addAccessRule}
            </HubButton>
          ) : (
            <p data-scope="space-channel-access" data-part="hint"
              className="hub-has-scope hub-scope-space-channel-access hub-has-part hub-part-hint"
            >
              {text.addAccessNoneLeft}
            </p>
          )}
          {dialog !== null && (
            <ScopedChannelAccessRuleDialog
              key={dialog.serial}
              open={dialogOpen}
              onClose={() => setDialogOpen(false)}
              spaceId={spaceId}
              channelId={channelId}
              grants={grants}
              members={members}
              roles={roles}
              editing={dialog.editing}
            />
          )}
        </>
      )}
    </section>
  );
}
