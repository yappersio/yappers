import type { SettingsGroupId, SettingsSectionId } from "./settingsSections";

export function groupLabel(
  group: SettingsGroupId,
  messages: {
    groupAccount: string;
    groupExperience: string;
    groupNetwork: string;
    groupSystem: string;
  },
): string {
  switch (group) {
    case "account":
      return messages.groupAccount;
    case "experience":
      return messages.groupExperience;
    case "network":
      return messages.groupNetwork;
    case "system":
      return messages.groupSystem;
  }
}

export function sectionLabel(
  id: SettingsSectionId,
  messages: {
    sectionProfile: string;
    sectionAccounts: string;
    sectionAppearance: string;
    sectionLanguage: string;
    sectionChat: string;
    sectionPrivacy: string;
    sectionActivity: string;
    sectionContribution: string;
    sectionStorage: string;
    sectionNetwork: string;
    sectionDevices: string;
    sectionAbout: string;
    sectionHelp: string;
    sectionDiagnostics: string;
    sectionVoice: string;
    sectionStickers: string;
    sectionBots: string;
    sectionWorkspaces: string;
  },
  mailboxSection: string,
  notificationsSection: string,
): string {
  switch (id) {
    case "profile":
      return messages.sectionProfile;
    case "accounts":
      return messages.sectionAccounts;
    case "privacy":
      return messages.sectionPrivacy;
    case "activity":
      return messages.sectionActivity;
    case "appearance":
      return messages.sectionAppearance;
    case "language":
      return messages.sectionLanguage;
    case "chat":
      return messages.sectionChat;
    case "workspaces":
      return messages.sectionWorkspaces;
    case "voice":
      return messages.sectionVoice;
    case "stickers":
      return messages.sectionStickers;
    case "bots":
      return messages.sectionBots;
    case "notifications":
      return notificationsSection;
    case "mailbox":
      return mailboxSection;
    case "contribution":
      return messages.sectionContribution;
    case "storage":
      return messages.sectionStorage;
    case "network":
      return messages.sectionNetwork;
    case "devices":
      return messages.sectionDevices;
    case "diagnostics":
      return messages.sectionDiagnostics;
    case "help":
      return messages.sectionHelp;
    case "about":
      return messages.sectionAbout;
  }
}
