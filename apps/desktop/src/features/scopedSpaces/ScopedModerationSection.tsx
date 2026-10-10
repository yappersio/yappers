// Space settings > Moderation: the local log for any moderation permission.
// Only moderate_messages also grants the review queue and word filter editor;
// manage_channels with delete_others_messages the old-message prune
// (P-MODERATION-SCALE).

import { useMemo } from "react";

import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";

import { ScopedReviewQueue } from "./ScopedReviewQueue";
import { ScopedWordFilterEditor } from "./ScopedWordFilterEditor";
import { scopedAuthor, scopedMemberNames } from "./scopedTimelineAdapter";
import type { ScopedQueryEntry } from "./scopedSpaceQueryStore";
import { ScopedModerationLog } from "./ScopedModerationLog";
import { ScopedPruneControl } from "./ScopedPruneControl";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { useMobileCopy } from "../../mobile/mobileCopy";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";

export function ScopedModerationSection({
  spaceId,
  spaceName,
  channels,
  membersEntry,
  canDeleteOthers,
  canModerateMessages,
  canPrune,
  rolesEntry,
}: {
  spaceId: string;
  /** What the prune's confirmation asks typed. */
  spaceName: string;
  channels: readonly ScopedChannelSummary[];
  membersEntry: ScopedQueryEntry | null;
  /** The reader holds `delete_others_messages`: Delete on other people's held messages too. */
  canDeleteOthers: boolean;
  canModerateMessages: boolean;
  /** The reader holds `manage_channels` and `delete_others_messages`: it may delete old messages. */
  canPrune: boolean;
  rolesEntry: ScopedQueryEntry | null;
}) {
  const { messages } = useI18n();
  const copy = useMobileCopy();
  const mobile = isMobileRuntime();
  const members = membersEntry?.kind === "members" ? membersEntry.members : null;
  const memberNames = useMemo(() => scopedMemberNames(members ?? []), [members]);
  // Authors are named as the timeline names them: the reader's own name, a friend's, the member's.
  const contacts = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.contacts
      : null,
  );
  const localName = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? (state.loadState.snapshot.account.profile?.displayName ?? null)
      : null,
  );
  // The local account is the member the list flags; until the list is read, no held message is "mine".
  const accountId = members?.find((member) => member.isLocal)?.accountId ?? "";
  const nameOf = useMemo(
    () => (author: string) =>
      scopedAuthor(author, {
        localAccountId: accountId,
        localName,
        youLabel: messages.scopedSpaces.authorYou,
        contacts: contacts ?? [],
        memberNames,
      }).name,
    [accountId, contacts, localName, memberNames, messages.scopedSpaces.authorYou],
  );
  const channelNames = useMemo(
    () => new Map(channels.map((channel) => [channel.channelId, channel.name])),
    [channels],
  );
  const roleNames = useMemo(() => new Map(rolesEntry?.kind === "roles"
    ? rolesEntry.roles.map((role) => [role.roleId, role.name]) : []), [rolesEntry]);
  const logNames = useMemo(() => ({ accounts: memberNames, channels: channelNames, roles: roleNames }),
    [memberNames, channelNames, roleNames]);

  return (
    <div data-scope="word-filter" data-part="section"
      className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-section"
    >
      {mobile && <HubCallout tone="info" title={messages.spaceAdmin.sectionTitles.moderation}>{copy.advancedModerationDesktop}</HubCallout>}
      {canPrune && !mobile && <ScopedPruneControl spaceId={spaceId} spaceName={spaceName} />}
      <ScopedModerationLog spaceId={spaceId} names={logNames} />
      {canModerateMessages && !mobile && <>
        <ScopedReviewQueue
          spaceId={spaceId}
          accountId={accountId}
          channelNames={channelNames}
          nameOf={nameOf}
          canDeleteOthers={canDeleteOthers}
        />
        <h5 data-scope="word-filter" data-part="group-title" data-type="panel-title"
          className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-group-title"
        >
          {messages.wordFilter.section.filterTitle}
        </h5>
        <ScopedWordFilterEditor spaceId={spaceId} />
      </>}
    </div>
  );
}
