import { CloseIcon } from "../../shared/ui/icons/HubIcons";

import { useI18n } from "../../i18n/I18nProvider";
import { userTextLang } from "../../shared/theme/userTextLang";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";

import { ScopedChannelAccessSection } from "./ScopedChannelAccessSection";
import { ScopedChannelIconSection } from "./ScopedChannelIconSection";
import { ScopedChannelPermissionsSection } from "./ScopedChannelPermissionsSection";
import { ScopedSlowModeSetting } from "./ScopedPacingSettings";
import type { ScopedQueryEntry } from "./scopedSpaceQueryStore";

/**
 * The open channel's settings in the context column (design-system 10.6,
 * ADR 0055 plan slice S36c), for an account holding `manage_channels`: the
 * header "#name settings" with close, then the Icon section (test round 1,
 * T19), slow mode (P-MODERATION-SCALE), the Access section and, for an account
 * that also holds `manage_roles` (`canEditPermissions`), the Permissions section
 * (7f). The route keys it by channel, so nothing picked or pending for one
 * channel carries over to the next.
 */
export function ScopedChannelSettingsPanel({
  spaceId,
  channelId,
  channelName,
  channelIcon,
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
  const members = membersEntry?.kind === "members" ? membersEntry.members : [];
  const roles = rolesEntry?.kind === "roles" ? rolesEntry.roles : [];
  const title = messages.scopedSpaces.channelSettingsTitle(channelName);

  return (
    <section data-scope="space-channel-settings" data-part="root" aria-label={title}
      className="hub-has-scope hub-scope-space-channel-settings hub-has-part hub-part-root"
    >
      <header data-scope="space-channel-settings" data-part="header"
        className="hub-has-scope hub-scope-space-channel-settings hub-has-part hub-part-header"
      >
        <h2 data-scope="space-channel-settings" data-part="title" lang={userTextLang(channelName)}
          className="hub-has-scope hub-scope-space-channel-settings hub-has-part hub-part-title"
        >
          {title}
        </h2>
        <HubIconButton
          label={messages.scopedSpaces.closePanel}
          size="sm"
          icon={<CloseIcon aria-hidden="true" size={18} />}
          onClick={onClose}
        />
      </header>
      <div data-scope="space-channel-settings" data-part="body"
        className="hub-has-scope hub-scope-space-channel-settings hub-has-part hub-part-body"
      >
        <ScopedChannelIconSection spaceId={spaceId} channelId={channelId} icon={channelIcon} />
        <ScopedSlowModeSetting spaceId={spaceId} channelId={channelId} />
        <ScopedChannelAccessSection
          spaceId={spaceId}
          channelId={channelId}
          entry={accessEntry}
          members={members}
          roles={roles}
        />
        {canEditPermissions && (
          <ScopedChannelPermissionsSection
            spaceId={spaceId}
            channelId={channelId}
            entry={permissionsEntry}
            roles={roles}
          />
        )}
      </div>
    </section>
  );
}
