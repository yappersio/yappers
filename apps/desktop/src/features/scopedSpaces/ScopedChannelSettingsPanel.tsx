import { Settings } from "lucide-react";

import { useI18n } from "../../i18n/I18nProvider";
import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { SolidSurface } from "../../shared/ui/material/Surfaces";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";

import { ScopedChannelAccessSection } from "./ScopedChannelAccessSection";
import type { ScopedQueryEntry } from "./scopedSpaceQueryStore";

/**
 * The open channel's settings (ADR 0055 plan slice S36c), for an account
 * holding `manage_channels`: today its "Access" section alone. One toggled
 * `<aside>` owned by the route beside `ScopedSpaceSettingsPanel.tsx` and
 * `ScopedMemberPanel.tsx`, so opening it replaces either rather than stacking
 * a second rail. The route keys it by channel, so nothing picked or pending
 * for one channel carries over to the next.
 */
export function ScopedChannelSettingsPanel({
  spaceId,
  channelId,
  channelName,
  accessEntry,
  membersEntry,
  rolesEntry,
  onClose,
}: {
  spaceId: string;
  channelId: string;
  channelName: string;
  accessEntry: ScopedQueryEntry | null;
  membersEntry: ScopedQueryEntry | null;
  rolesEntry: ScopedQueryEntry | null;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const members = membersEntry?.kind === "members" ? membersEntry.members : [];
  const roles = rolesEntry?.kind === "roles" ? rolesEntry.roles : [];
  const title = messages.scopedSpaces.channelSettingsTitle(channelName);

  return (
    <SolidSurface
      as="aside"
      className="scoped-space-settings-panel scoped-channel-settings-panel"
      aria-label={title}
    >
      <header className="scoped-side-panel-header">
        <h2>
          <Settings aria-hidden="true" size={16} />
          {title}
        </h2>
        <HubIconButton label={messages.scopedSpaces.closePanel} size="compact" onClick={onClose}>
          <CloseIcon aria-hidden="true" size={15} />
        </HubIconButton>
      </header>

      <ScopedChannelAccessSection
        spaceId={spaceId}
        channelId={channelId}
        entry={accessEntry}
        members={members}
        roles={roles}
      />
    </SolidSurface>
  );
}
