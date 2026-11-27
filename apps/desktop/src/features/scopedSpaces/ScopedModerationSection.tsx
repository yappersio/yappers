// Space settings > Moderation: the reports and the held messages first (the work waiting), then the
// local log for any moderation permission.
// Only moderate_messages also grants the held-messages queue and word filter editor;
// manage_channels with delete_others_messages the old-message prune
// (P-MODERATION-SCALE).

import { mayReadReports } from "../reporting/reportPermissions";
import { useMemo } from "react";

import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";

import { ScopedAutoModEditor } from "./ScopedAutoModEditor";
import { ScopedReviewQueue } from "./ScopedReviewQueue";
import { ScopedWordFilterEditor } from "./ScopedWordFilterEditor";
import { scopedAuthor, scopedMemberNames } from "./scopedTimelineAdapter";
import type { ScopedQueryEntry } from "./scopedSpaceQueryStore";
import { ScopedModerationLog } from "./ScopedModerationLog";
import { ScopedPruneControl } from "./ScopedPruneControl";
import { ScopedReports } from "../reporting/ScopedReports";
import { ScopedBannedPage } from "./ScopedBannedPage";
import { ScopedRaidControl } from "./ScopedRaidControl";

export function ScopedModerationSection({
  permissions,
  spaceId,
  spaceName,
  channels,
  membersEntry,
  canDeleteOthers,
  canModerateMessages,
  canPrune,
  rolesEntry,
}: {
  permissions: readonly string[];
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
  // A banned person is named only when this device knows their name; never by an id.
  const banNaming = useMemo(
    () => ({
      nameOf: (author: string) => {
        const named = scopedAuthor(author, {
          localAccountId: accountId,
          localName,
          youLabel: messages.scopedSpaces.authorYou,
          contacts: contacts ?? [],
          memberNames,
        });
        return named.kind === "id" ? null : named.name;
      },
    }),
    [accountId, contacts, localName, memberNames, messages.scopedSpaces.authorYou],
  );
  const channelNames = useMemo(
    () => new Map(channels.map((channel) => [channel.channelId, channel.name])),
    [channels],
  );
  const roles = useMemo(
    () => (rolesEntry?.kind === "roles"
      ? rolesEntry.roles.map((role) => ({ roleId: role.roleId, name: role.name }))
      : []),
    [rolesEntry],
  );
  const roleNames = useMemo(
    () => new Map(roles.map((role) => [role.roleId, role.name])),
    [roles],
  );
  const logNames = useMemo(() => ({ accounts: memberNames, channels: channelNames, roles: roleNames }),
    [memberNames, channelNames, roleNames]);

  return (
    <div data-scope="word-filter" data-part="section"
      className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-section"
    >
      {mayReadReports(permissions) && <>
        <h5 data-scope="word-filter" data-part="group-title" data-type="panel-title"
          className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-group-title"
        >
          {messages.reporting.reports}
        </h5>
        <ScopedReports spaceId={spaceId} permissions={permissions} />
      </>}
      {canModerateMessages && (
        <ScopedReviewQueue
          spaceId={spaceId}
          accountId={accountId}
          channelNames={channelNames}
          nameOf={nameOf}
          canDeleteOthers={canDeleteOthers}
        />
      )}
      {permissions.includes("ban") && <ScopedRaidControl spaceId={spaceId} />}
      {(permissions.includes("ban") || permissions.includes("unban")) && (
        <ScopedBannedPage spaceId={spaceId} naming={banNaming} />
      )}
      {canPrune && <ScopedPruneControl spaceId={spaceId} spaceName={spaceName} />}
      <ScopedModerationLog spaceId={spaceId} names={logNames} />
      {canModerateMessages && <>
        <h5 data-scope="word-filter" data-part="group-title" data-type="panel-title"
          className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-group-title"
        >
          {messages.wordFilter.section.filterTitle}
        </h5>
        <ScopedWordFilterEditor spaceId={spaceId} />
        <h5 data-scope="automod" data-part="group-title" data-type="panel-title"
          className="hub-has-scope hub-scope-automod hub-has-part hub-part-group-title"
        >
          {messages.autoMod.section.title}
        </h5>
        <ScopedAutoModEditor spaceId={spaceId} roles={roles} />
      </>}
    </div>
  );
}
