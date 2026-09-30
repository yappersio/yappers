// Identity strip (design-system 9.7): the bottom of the nav column -- your
// avatar (generated art) with a presence square, and a button with your
// display name, a secondary line (your status text, else "This device") and
// this device's node id, which opens Edit profile; then the lock button
// (only while an app password is set; test round 1, T30) and Settings. Mute
// and Deafen live in the voice panel above it while this device is in a voice
// channel (owner 2026-09-28: the strip no longer repeats them). The presence
// square states only what this device knows of itself: online while its
// network runs.

import { Settings } from "lucide-react";
import { useNavigate } from "react-router";

import type { ProfileSnapshot } from "../../bridge/backend";
import { LockButton } from "../../features/lock/LockButton";
import { useI18n } from "../../i18n/I18nProvider";
import { userTextLang } from "../../shared/theme/userTextLang";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { buildSettingsRoute, productLocationState } from "../router/routeDescriptors";
import { nodeLabel } from "./StatusPill";

export interface IdentityStripProps {
  accountId: string;
  profile: ProfileSnapshot | null;
  /** This device's id, printed as its node id; `null` while unknown. */
  deviceId: string | null;
  /** Whether this device's network runs (the presence square); `null` while unknown. */
  online: boolean | null;
}

export function IdentityStrip({ accountId, profile, deviceId, online }: IdentityStripProps) {
  const { messages } = useI18n();
  const navigate = useNavigate();
  const openModal = useUtilityStore((state) => state.openModal);
  const text = messages.shell.identity;
  const name = profile?.displayName ?? null;
  const secondary = profile?.status ?? text.thisDevice;
  const shownName = name ?? text.noProfile;
  return (
    <section data-scope="identity-strip" data-part="root" aria-label={text.label}>
      <HubAvatar
        seed={accountId}
        name={name ?? ""}
        size="md"
        presence={online === null ? null : online ? "online" : "offline"}
      />
      {online !== null && (
        <span data-scope="identity-strip" data-part="presence-text" className="hub-visually-hidden">
          {online ? text.online : text.offline}
        </span>
      )}
      <button
        type="button"
        data-scope="identity-strip"
        data-part="text"
        aria-label={text.editProfileOf(shownName)}
        data-focus-origin="profile-trigger"
        onClick={() =>
          void openModal({
            kind: "profile-edit",
            target: { accountId },
            origin: "profile-trigger",
          })
        }
      >
        <span
          data-scope="identity-strip"
          data-part="name"
          data-type="author"
          data-truncate=""
          lang={name === null ? undefined : userTextLang(name)}
        >
          {shownName}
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
        {deviceId !== null && (
          <span data-scope="identity-strip" data-part="node" data-type="meta" data-numeric="" data-truncate="">
            {messages.shell.status.node(nodeLabel(deviceId))}
          </span>
        )}
      </button>
      <div data-scope="identity-strip" data-part="actions">
        <LockButton />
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
