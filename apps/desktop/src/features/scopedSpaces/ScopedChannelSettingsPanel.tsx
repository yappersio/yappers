import { useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubTabs } from "../../shared/ui/primitive/HubTabs";
import type { ScopedCoverSummary } from "../../bridge/scopedCoverBridge";
import type { ScopedChannelType } from "../../bridge/scopedSpacesBridge";

import { ScopedChannelAccessSection } from "./ScopedChannelAccessSection";
import { ScopedChannelIconSection } from "./ScopedChannelIconSection";
import { ScopedChannelPermissionsSection } from "./ScopedChannelPermissionsSection";
import { ScopedChannelCoverSection } from "./ScopedCoverSections";
import { ScopedSlowModeSetting } from "./ScopedPacingSettings";
import { ScopedForumTagsSection } from "./threads/ScopedForumTagsSection";
import type { ScopedQueryEntry } from "./scopedSpaceQueryStore";

/**
 * A channel's settings (design-system 10.6, ADR 0055 plan slice S36c; #55, decision 2026-10-15) as
 * their own modal for an account holding `manage_channels`: one header ("#name settings") and one
 * close; on a wide screen the sections are tabs under its header -- Icon (test round 1, T19), Cover,
 * Slow mode (P-MODERATION-SCALE), Access, for a forum its post Tags, and, for an account that also holds `manage_roles`
 * (`canEditPermissions`), Permissions (7f) -- and on a phone a full-screen page with the sections one
 * under the other. Every entry point (the channel row's menu, its gear) opens this one surface. The
 * route keys it by channel, so nothing picked or pending for one channel carries over to the next.
 */
export function ScopedChannelSettingsPanel({
  spaceId,
  channelId,
  channelName,
  channelIcon,
  channelCover,
  channelType,
  categoryName,
  accessEntry,
  permissionsEntry,
  canEditPermissions,
  membersEntry,
  rolesEntry,
  onClose,
}: {
  spaceId: string;
  channelId: string;
  channelName: string;
  /** The channel's icon (a library id) now, or `null`. */
  channelIcon: string | null;
  /** The channel's cover now, or `null`. */
  channelCover: ScopedCoverSummary | null;
  /** The channel's type: a forum's settings add its post tags. */
  channelType: ScopedChannelType | null;
  /** The name of the category the channel sits in, if any. */
  categoryName: string | null;
  accessEntry: ScopedQueryEntry | null;
  /** What the account may do in the channel, with the channel's permission rules. */
  permissionsEntry: ScopedQueryEntry | null;
  /** The account may write the channel's permission rules (`manage_roles`). */
  canEditPermissions: boolean;
  membersEntry: ScopedQueryEntry | null;
  rolesEntry: ScopedQueryEntry | null;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const members = membersEntry?.kind === "members" ? membersEntry.members : [];
  const roles = rolesEntry?.kind === "roles" ? rolesEntry.roles : [];
  const title = text.channelSettingsTitle(channelName);
  const [tab, setTab] = useState("icon");

  const sections = [
    { id: "icon", label: messages.createForms.channelIconLabel,
      content: <ScopedChannelIconSection spaceId={spaceId} channelId={channelId} icon={channelIcon} /> },
    { id: "cover", label: messages.covers.coverLabel,
      content: <ScopedChannelCoverSection spaceId={spaceId} channelId={channelId} cover={channelCover} /> },
    { id: "slow-mode", label: text.slowModeLabel, content: <ScopedSlowModeSetting spaceId={spaceId} channelId={channelId} /> },
    { id: "access", label: text.channelAccessHeading,
      content: <ScopedChannelAccessSection spaceId={spaceId} channelId={channelId} entry={accessEntry} members={members} roles={roles} /> },
    ...(channelType === "forum" ? [{ id: "tags", label: messages.threads.forumTagsTab,
      content: <ScopedForumTagsSection spaceId={spaceId} channelId={channelId} /> }] : []),
    ...(canEditPermissions ? [{ id: "permissions", label: text.channelPermissionsHeading,
      content: <ScopedChannelPermissionsSection spaceId={spaceId} channelId={channelId} channelName={channelName} categoryName={categoryName} entry={permissionsEntry} roles={roles} /> }] : []),
  ];

  return (
    <HubDialog
      open
      onClose={onClose}
      // The title mixes the UI's words with the channel's name: it keeps the UI's language.
      title={title}
      closeLabel={text.closePanel}
      size="lg"
      contentProps={{ "data-channel-settings": "", "data-mobile-page": "" }}
    >
      {isMobileRuntime() ? (
        <div data-scope="space-channel-settings" data-part="body"
          className="hub-has-scope hub-scope-space-channel-settings hub-has-part hub-part-body"
        >
          {sections.map((section) => <div key={section.id}>{section.content}</div>)}
        </div>
      ) : (
        <HubTabs
          label={title}
          value={sections.some((section) => section.id === tab) ? tab : "icon"}
          onValueChange={setTab}
          closeLabel={() => ""}
          items={sections}
        />
      )}
    </HubDialog>
  );
}
