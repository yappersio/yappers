import { Crown, Laptop, UsersRound } from "lucide-react";

import type { AppSnapshot, ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { SolidSurface } from "../../shared/ui/material/Surfaces";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";

import { ScopedInvitePanel } from "./ScopedInvitePanel";
import { fetchScopedSpaceMembers } from "./scopedSpaceQueries";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "./scopedSpaceQueryStore";
import { scopedAccountIdPrefix, scopedListPhase } from "./scopedSpaceViewModel";

/**
 * The selected Space's member list, opened like the legacy member rail --
 * a toggled `<aside>` owned by the route, not a global Utility Layer
 * inspector (ADR 0055 plan slice S7b2c, brief item 1). Owner and local
 * account are marked from the member row's own `isOwner`/`isLocal` fields;
 * for the owner, the targeted-invite surface (brief item 2) renders below
 * the list.
 */
export function ScopedMemberPanel({
  spaceId,
  isOwner,
  entry,
  contacts,
  onSnapshot,
  onClose,
}: {
  spaceId: string;
  isOwner: boolean;
  entry: ScopedQueryEntry | null;
  contacts: readonly ContactSnapshot[];
  onSnapshot(snapshot: AppSnapshot): void;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const data = entry?.kind === "members" ? entry : null;
  const members = data?.members ?? [];
  const phase = scopedListPhase(entry, members.length);

  return (
    <SolidSurface
      as="aside"
      className="scoped-member-panel"
      aria-label={messages.scopedSpaces.memberPanelTitle}
    >
      <header className="scoped-side-panel-header">
        <h2>
          <UsersRound aria-hidden="true" size={16} />
          {messages.scopedSpaces.memberPanelTitle}
        </h2>
        <HubIconButton label={messages.scopedSpaces.closePanel} size="compact" onClick={onClose}>
          <CloseIcon aria-hidden="true" size={15} />
        </HubIconButton>
      </header>

      {phase === "loading" && (
        <div role="status" aria-label={messages.scopedSpaces.memberPanelLoading}>
          <HubSkeleton shape="line" width="medium" />
          <HubSkeleton shape="line" width="short" />
        </div>
      )}

      {phase === "error" && (
        <HubEmptyState
          title={messages.scopedSpaces.memberPanelErrorTitle}
          description={messages.scopedSpaces.errorMessage(entry?.errorCode ?? null)}
        >
          <HubIconButton
            label={messages.scopedSpaces.retry}
            size="compact"
            onClick={() => void fetchScopedSpaceMembers(scopedSpaceQueryStore, spaceId)}
          >
            <UsersRound aria-hidden="true" size={15} />
          </HubIconButton>
        </HubEmptyState>
      )}

      {phase === "empty" && (
        <HubEmptyState description={messages.scopedSpaces.memberPanelEmpty} />
      )}

      {phase === "ready" && (
        <ul className="scoped-member-list">
          {members.map((member) => (
            <li key={member.accountId}>
              <span className="scoped-member-identity">
                {scopedAccountIdPrefix(member.accountId)}
              </span>
              <span className="scoped-member-badges">
                {member.isOwner && (
                  <span className="scoped-member-badge scoped-member-badge-owner">
                    <Crown aria-hidden="true" size={12} />
                    {messages.scopedSpaces.ownerBadge}
                  </span>
                )}
                {member.isLocal && (
                  <span className="scoped-member-badge scoped-member-badge-local">
                    <Laptop aria-hidden="true" size={12} />
                    {messages.scopedSpaces.localAccountBadge}
                  </span>
                )}
              </span>
            </li>
          ))}
        </ul>
      )}

      {isOwner && (
        <ScopedInvitePanel spaceId={spaceId} contacts={contacts} onSnapshot={onSnapshot} />
      )}
    </SolidSurface>
  );
}
