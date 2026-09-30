import type {
  ActivityItemSnapshot,
  ContactSnapshot,
  ContentProviderActivitySnapshot,
  DeviceSnapshot,
} from "../../bridge/backend";
import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import type { ExperienceId } from "../../shared/theme/experiences";
import type { ProductSettingsSection } from "../router/routeDescriptors";

/** The palette's groups, in the order it shows them (design-system 7.9). */
export type CommandGroup =
  | "actions"
  | "spaces"
  | "channels"
  | "people"
  | "messages"
  | "places"
  | "appearance"
  | "devices"
  | "activity"
  | "settings";

export type CommandIcon =
  | "home"
  | "people"
  | "message"
  | "device"
  | "activity"
  | "settings"
  | "add-person"
  | "space"
  | "channel"
  | "voice"
  | "voice-leave"
  | "mute"
  | "appearance"
  | "keyboard";

export type CommandIntent =
  | {
      kind: "navigate";
      route:
        | { kind: "home" | "people" | "messages" | "devices" | "activity" }
        | { kind: "settings"; section: SettingsSectionId | null };
    }
  | { kind: "open-person"; accountId: string }
  | { kind: "open-message"; accountId: string }
  | {
      kind: "open-device";
      deviceId: string;
      deviceGeneration: number;
    }
  | { kind: "open-activity"; deliveryId: string | null }
  | { kind: "add-person"; code: string | null }
  | { kind: "open-space"; spaceId: string }
  | { kind: "open-channel"; spaceId: string; channelId: string }
  | { kind: "join-voice"; spaceId: string; channelId: string }
  | { kind: "leave-voice" }
  | { kind: "toggle-mute" }
  | { kind: "switch-experience"; experience: ExperienceId }
  | { kind: "open-shortcuts" };

export type SettingsSectionId = ProductSettingsSection;

export interface CommandResult {
  id: string;
  group: CommandGroup;
  title: string;
  subtitle: string | null;
  keywords: readonly string[];
  icon: CommandIcon;
  intent: CommandIntent;
  sourceRevision: number;
  safeRecentDestination: boolean;
  /** A user-written name in the title: its own language, for casing (design-system 3.6). */
  titleLang?: "tr";
  /** A channel's own icon (a library id, test round 1, T19), drawn in place of `icon`'s glyph. */
  gameIcon?: string | null;
}

export interface CommandRecent {
  destinationId: string;
  usedAtMs: number;
}

/** A Space the account is a member of, as the palette lists it. */
export interface CommandSpace {
  spaceId: string;
  name: string;
}

/** A Space's cached channel list (only cached lists are searched; nothing is fetched to search). */
export interface CommandSpaceChannels {
  spaceId: string;
  spaceName: string;
  channels: readonly ScopedChannelSummary[];
}

export interface CommandProviderContext {
  sourceRevision: number;
  accountId: string | null;
  contacts: readonly ContactSnapshot[];
  devices: readonly DeviceSnapshot[];
  /** A device's name as the interface shows it everywhere (`deviceDisplayName`). */
  deviceName(device: DeviceSnapshot): string;
  recentActivity: readonly ActivityItemSnapshot[];
  providerActivity: readonly ContentProviderActivitySnapshot[];
  spaces: readonly CommandSpace[];
  channels: readonly CommandSpaceChannels[];
  /** The voice channel this device is in, or null. */
  voice: { spaceId: string; channelId: string; muted: boolean } | null;
  /** The experience on screen and every experience's name. */
  appearance: { current: ExperienceId; names: Readonly<Record<ExperienceId, string>> };
}

export interface CommandCopy {
  places: Record<
    "home" | "people" | "messages" | "devices" | "activity" | "settings",
    readonly [title: string, subtitle: string, ...keywords: string[]]
  >;
  settings: Record<
    SettingsSectionId,
    readonly [title: string, subtitle: string, ...keywords: string[]]
  >;
  actions: {
    addPerson: readonly [title: string, subtitle: string, ...keywords: string[]];
    addPersonCode: readonly [
      title: string,
      subtitle: string,
      ...keywords: string[],
    ];
    shortcuts: readonly [title: string, subtitle: string, ...keywords: string[]];
  };
  personSubtitle: string;
  conversationSubtitle: string;
  deviceSubtitle(device: DeviceSnapshot): string;
  activitySubtitle(item: ActivityItemSnapshot): string;
  providerActivityTitle: string;
  providerActivitySubtitle(item: ContentProviderActivitySnapshot): string;
  spaceSubtitle: string;
  channelSubtitle(spaceName: string): string;
  voice: {
    join(channel: string): string;
    joinSubtitle(spaceName: string): string;
    leave: string;
    mute: string;
    unmute: string;
    sessionSubtitle: string;
    keywords: readonly string[];
  };
  appearance: {
    switchTo(experience: string): string;
    subtitle: string;
    keywords: readonly string[];
  };
}

export interface CommandProvider {
  id: CommandGroup;
  collect(context: CommandProviderContext, copy: CommandCopy): CommandResult[];
}
