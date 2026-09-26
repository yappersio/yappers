// Identity strip (design-system 9.7): the bottom of the nav column -- your
// avatar (generated art) with a presence square, and a button with your
// display name, a secondary line (your status text, else "This device") and
// this device's node id, which opens Edit profile; then three icon buttons:
// Mute and Deafen through the voice actions (the same toggles as the
// shortcuts and the voice panel, usable while this device is in a voice
// channel) and Settings. The presence square states only what this device
// knows of itself: online while its network runs.

import { HeadphoneOff, Headphones, Mic, MicOff, Settings } from "lucide-react";
import { useNavigate } from "react-router";

import type { ProfileSnapshot } from "../../bridge/backend";
import { scopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { toggleScopedVoiceFlag } from "../../features/scopedSpaces/scopedVoiceActions";
import { scopedVoiceStore, useScopedVoiceStore } from "../../features/scopedSpaces/scopedVoiceStore";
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
  const channel = useScopedVoiceStore((state) => state.voice?.channel ?? null);
  const pending = useScopedVoiceStore((state) => state.pending !== null);
  const text = messages.shell.identity;
  const name = profile?.displayName ?? null;
  const secondary = profile?.status ?? text.thisDevice;
  const shownName = name ?? text.noProfile;
  const toggle = (control: "mute" | "deafen") =>
    void toggleScopedVoiceFlag(scopedVoiceStore, scopedSpaceQueryStore, control);
  return (
    <section data-scope="identity-strip" data-part="root" aria-label={text.label}>
      <HubAvatar seed={accountId} name={name ?? ""} size="md" />
      {online !== null && (
        <span
          data-scope="identity-strip"
          data-part="presence"
          data-presence={online ? "online" : "offline"}
          role="img"
          aria-label={online ? text.online : text.offline}
        />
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
        <HubIconButton
          size="sm"
          label={text.mute}
          icon={<Mic size={15} aria-hidden="true" />}
          iconAlt={<MicOff size={15} aria-hidden="true" />}
          pressed={channel === null ? undefined : channel.muted}
          disabled={channel === null || pending}
          onClick={() => toggle("mute")}
        />
        <HubIconButton
          size="sm"
          label={text.deafen}
          icon={<Headphones size={15} aria-hidden="true" />}
          iconAlt={<HeadphoneOff size={15} aria-hidden="true" />}
          pressed={channel === null ? undefined : channel.deafened}
          disabled={channel === null || pending}
          onClick={() => toggle("deafen")}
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
