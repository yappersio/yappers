import type {
  ActivityItemSnapshot,
  ContactSnapshot,
  ContentProviderActivitySnapshot,
  DeviceSnapshot,
} from "../../bridge/backend";
import type { ProductSettingsSection } from "../router/routeDescriptors";

export type CommandGroup =
  | "actions"
  | "people"
  | "messages"
  | "devices"
  | "activity"
  | "places"
  | "settings";

export type CommandIcon =
  | "home"
  | "people"
  | "message"
  | "device"
  | "activity"
  | "settings"
  | "add-person"
  | "recovery";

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
  | { kind: "resume-backup" }
  | { kind: "open-recovery" };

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
}

export interface CommandRecent {
  destinationId: string;
  usedAtMs: number;
}

export type CommandAccountMode =
  | "uninitialized"
  | "backup-pending"
  | "recovery"
  | "ready";

export interface CommandProviderContext {
  mode: CommandAccountMode;
  sourceRevision: number;
  accountId: string | null;
  contacts: readonly ContactSnapshot[];
  devices: readonly DeviceSnapshot[];
  recentActivity: readonly ActivityItemSnapshot[];
  providerActivity: readonly ContentProviderActivitySnapshot[];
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
    resumeBackup: readonly [
      title: string,
      subtitle: string,
      ...keywords: string[],
    ];
    recovery: readonly [title: string, subtitle: string, ...keywords: string[]];
  };
  personSubtitle: string;
  conversationSubtitle: string;
  deviceSubtitle(device: DeviceSnapshot): string;
  activitySubtitle(item: ActivityItemSnapshot): string;
  providerActivityTitle: string;
  providerActivitySubtitle(item: ContentProviderActivitySnapshot): string;
}

export interface CommandProvider {
  id: CommandGroup;
  maxResults: number;
  collect(context: CommandProviderContext, copy: CommandCopy): CommandResult[];
}
