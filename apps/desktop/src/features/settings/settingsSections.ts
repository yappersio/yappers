// The settings navigator's sections and groups (design-system 10.12.1), one
// list every section the route supports (fixing F-01 and F-11: Language used
// to have a route but no navigator entry). Pure and data-only: labels and
// descriptions come from the i18n catalogs, kept by the caller.

import {
  Bell,
  Bot,
  CircleHelp,
  CircleUserRound,
  Database,
  HardDrive,
  Inbox,
  Info,
  Activity,
  Gauge,
  Languages,
  MessageCircle,
  PanelsTopLeft,
  Mic,
  MonitorSmartphone,
  Network,
  Palette,
  ShieldCheck,
  Sticker,
  Users,
  type LucideIcon,
} from "lucide-react";

export const settingsGroupIds = ["account", "experience", "network", "system"] as const;
export type SettingsGroupId = (typeof settingsGroupIds)[number];

export const settingsSectionIds = [
  "profile",
  "accounts",
  "privacy",
  "activity",
  "appearance",
  "language",
  "chat",
  "voice",
  "stickers",
  "bots",
  "workspaces",
  "notifications",
  "mailbox",
  "contribution",
  "storage",
  "network",
  "devices",
  "diagnostics",
  "help",
  "about",
] as const;

export type SettingsSectionId = (typeof settingsSectionIds)[number];

export interface SettingsSectionDescriptor {
  id: SettingsSectionId;
  group: SettingsGroupId;
  icon: LucideIcon;
}

/** Every section, in navigator order within its group (design-system 10.12.1). */
export const SETTINGS_SECTIONS: readonly SettingsSectionDescriptor[] = [
  { id: "profile", group: "account", icon: CircleUserRound },
  { id: "accounts", group: "account", icon: Users },
  { id: "privacy", group: "account", icon: ShieldCheck },
  { id: "activity", group: "account", icon: Gauge },
  { id: "appearance", group: "experience", icon: Palette },
  { id: "language", group: "experience", icon: Languages },
  { id: "chat", group: "experience", icon: MessageCircle },
  { id: "voice", group: "experience", icon: Mic },
  { id: "stickers", group: "experience", icon: Sticker },
  { id: "bots", group: "experience", icon: Bot },
  { id: "workspaces", group: "experience", icon: PanelsTopLeft },
  { id: "notifications", group: "experience", icon: Bell },
  { id: "mailbox", group: "network", icon: Inbox },
  { id: "contribution", group: "network", icon: HardDrive },
  { id: "storage", group: "network", icon: Database },
  { id: "network", group: "network", icon: Network },
  { id: "devices", group: "system", icon: MonitorSmartphone },
  { id: "diagnostics", group: "system", icon: Activity },
  { id: "help", group: "system", icon: CircleHelp },
  { id: "about", group: "system", icon: Info },
];

export function isSettingsSectionId(value: string | undefined): value is SettingsSectionId {
  return value !== undefined && (settingsSectionIds as readonly string[]).includes(value);
}

/** The sections of one group, in navigator order. */
export function settingsSectionsOf(group: SettingsGroupId): readonly SettingsSectionDescriptor[] {
  return SETTINGS_SECTIONS.filter((section) => section.group === group);
}
