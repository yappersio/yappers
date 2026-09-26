// Identity strip (design-system 9.7): the bottom of the nav column -- your
// avatar (generated art), display name, a secondary line (your status text,
// else "This device") and two icon buttons, Edit profile and Settings. It
// never shows a presence it does not know.

import { Pencil, Settings } from "lucide-react";
import { useNavigate } from "react-router";

import type { ProfileSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { userTextLang } from "../../shared/theme/userTextLang";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { buildSettingsRoute, productLocationState } from "../router/routeDescriptors";

export function IdentityStrip({
  accountId,
  profile,
  mirror = false,
}: {
  accountId: string;
  profile: ProfileSnapshot | null;
  /** The copy riding through a portal: no focus origins of its own. */
  mirror?: boolean;
}) {
  const { messages } = useI18n();
  const navigate = useNavigate();
  const openModal = useUtilityStore((state) => state.openModal);
  const text = messages.shell.identity;
  const name = profile?.displayName ?? null;
  const secondary = profile?.status ?? text.thisDevice;
  return (
    <section data-scope="identity-strip" data-part="root" aria-label={text.label}>
      <HubAvatar seed={accountId} name={name ?? ""} size="md" />
      <div data-scope="identity-strip" data-part="text">
        <span
          data-scope="identity-strip"
          data-part="name"
          data-type="author"
          data-truncate=""
          lang={name === null ? undefined : userTextLang(name)}
        >
          {name ?? text.noProfile}
        </span>
        <span
          data-scope="identity-strip"
          data-part="secondary"
          data-type="meta"
          data-truncate=""
          lang={profile?.status == null ? undefined : userTextLang(secondary)}
        >
          {secondary}
        </span>
      </div>
      <div data-scope="identity-strip" data-part="actions">
        <HubIconButton
          size="sm"
          label={text.editProfile}
          icon={<Pencil size={15} aria-hidden="true" />}
          data-focus-origin={mirror ? undefined : "profile-trigger"}
          onClick={() =>
            void openModal({
              kind: "profile-edit",
              target: { accountId },
              origin: "profile-trigger",
            })
          }
        />
        <HubIconButton
          size="sm"
          label={text.settings}
          icon={<Settings size={15} aria-hidden="true" />}
          onClick={() =>
            void navigate(buildSettingsRoute("appearance"), { state: productLocationState(accountId) })
          }
        />
      </div>
    </section>
  );
}
