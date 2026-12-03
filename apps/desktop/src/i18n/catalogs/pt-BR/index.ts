import { isolateCatalog } from "../../isolateUserText";
import type { MessageCatalog } from "../../types";
import { inboxMessages, backupBuddyMessages, inboxTitles } from "./inbox";
import { reportingMessages } from "./reporting";
import { connectionPrivacyMessages } from "./connectionPrivacy";
import { backdropMessages } from "./backdrops";
import { activityMessages } from "./activity";
import { accountsMessages } from "./accounts";
import { appMessages } from "./app";
import { appearanceMessages } from "./appearance";
import { callsMessages } from "./calls";
import { chatLockMessages } from "./chatLock";
import { commandMessages } from "./command";
import { commonMessages } from "./common";
import { composerMessages } from "./composer";
import { createFormsMessages } from "./createForms";
import { deadhandMessages } from "./deadhand";
import { deviceMessages } from "./devices";
import { diagnosticsMessages } from "./diagnostics";
import { dmFilesMessages } from "./dmFiles";
import { downloadsMessages } from "./downloads";
import { dockMessages } from "./dock";
import { experienceHorizonMessages } from "./experienceHorizon";
import { experienceLensMessages } from "./experienceLens";
import { experienceNightMessages } from "./experienceNight";
import { experiencePixelMessages } from "./experiencePixel";
import { experienceRelayMessages } from "./experienceRelay";
import { experienceSkyMessages } from "./experienceSky";
import { feedbackMessages } from "./feedback";
import { firstSpaceMessages } from "./firstSpace";
import { expressionsMessages } from "./expressions";
import { friendSafetyMessages } from "./friendSafety";
import { groupsMessages } from "./groups";
import { helpMessages } from "./help";
import { homeMessages } from "./home";
import { iconPickerMessages } from "./iconPicker";
import { inviteFlowMessages } from "./inviteFlow";
import { lockMessages } from "./lock";
import { mailboxMessages } from "./mailbox";
import { messageBodyMessages } from "./messageBody";
import { messagesMessages } from "./messages";
import { mobileMessages } from "./mobile";
import { communityMessages } from "./community";
import { networkMessages } from "./network";
import { notificationsMessages } from "./notifications";
import { onboardingMessages } from "./onboarding";
import { peopleMessages } from "./people";
import { coversMessages } from "./covers";
import { photosMessages } from "./photos";
import { presenceMessages } from "./presence";
import { profileMessages } from "./profile";
import { recoveryMessages } from "./recovery";
import { salvageMessages } from "./salvage";
import { roleLooksMessages } from "./roleLooks";
import { scopedSpacesMessages } from "./scopedSpaces";
import { botCommandsMessages } from "./botCommands";
import { botMessagesMessages } from "./botMessages";
import { botsMessages } from "./bots";
import { threadsMessages } from "./threads";
import { forwardMessages } from "./forward";
import { screenShareMessages } from "./screenShare";
import { settingsMessages } from "./settings";
import { sharedContentMessages } from "./sharedContent";
import { spaceOnboardingMessages } from "./spaceOnboarding";
import { spaceTemplatesMessages } from "./spaceTemplates";
import { shellMessages } from "./shell";
import { shortCodesMessages } from "./shortCodes";
import { syncStatusMessages } from "./syncStatus";
import { spaceAdminMessages } from "./spaceAdmin";
import { spaceManageMessages } from "./spaceManage";
import { uiMessages } from "./ui";
import { updatesMessages } from "./updates";
import { viewerMessages } from "./viewer";
import { voiceMessages } from "./voice";
import { autoModMessages } from "./autoMod";
import { wordFilterMessages } from "./wordFilter";
import { webxdcMessages } from "./webxdc";
import { workspacesMessages } from "./workspaces";

export const ptBrCatalog: MessageCatalog = isolateCatalog({
  accounts: accountsMessages,
  inbox: inboxMessages,
  inboxTitles,
  backupBuddy: backupBuddyMessages,
  backdrops: backdropMessages,
  common: commonMessages,
  connectionPrivacy: connectionPrivacyMessages,
  command: commandMessages,
  app: appMessages,
  onboarding: onboardingMessages,
  people: peopleMessages,
  friendSafety: friendSafetyMessages,
  shortCodes: shortCodesMessages,
  devices: deviceMessages,
  diagnostics: diagnosticsMessages,
  dock: dockMessages,
  feedback: feedbackMessages,
  firstSpace: firstSpaceMessages,
  expressions: expressionsMessages,
  groups: groupsMessages,
  home: homeMessages,
  messages: messagesMessages,
  mobile: mobileMessages,
  messageBody: messageBodyMessages,
  scopedSpaces: scopedSpacesMessages,
  botCommands: botCommandsMessages,
  botMessages: botMessagesMessages,
  bots: botsMessages,
  threads: threadsMessages,
  forward: forwardMessages,
  dmFiles: dmFilesMessages,
  downloads: downloadsMessages,
  composer: composerMessages,
  sharedContent: sharedContentMessages,
  roleLooks: roleLooksMessages,
  createForms: createFormsMessages,
  voice: voiceMessages,
  calls: callsMessages,
  chatLock: chatLockMessages,
  screenShare: screenShareMessages,
  mailbox: mailboxMessages,
  network: networkMessages,
  community: communityMessages,
  activity: activityMessages,
  settings: settingsMessages,
  lock: lockMessages,
  deadhand: deadhandMessages,
  notifications: notificationsMessages,
  covers: coversMessages,
  photos: photosMessages,
  presence: presenceMessages,
  profile: profileMessages,
  recovery: recoveryMessages,
  salvage: salvageMessages,
  appearance: appearanceMessages,
  ui: uiMessages,
  updates: updatesMessages,
  iconPicker: iconPickerMessages,
  inviteFlow: inviteFlowMessages,
  viewer: viewerMessages,
  spaceOnboarding: spaceOnboardingMessages,
  spaceTemplates: spaceTemplatesMessages,
  shell: shellMessages,
  syncStatus: syncStatusMessages,
  spaceAdmin: spaceAdminMessages,
  spaceManage: spaceManageMessages,
  autoMod: autoModMessages,
  wordFilter: wordFilterMessages,
  workspaces: workspacesMessages,
  webxdc: webxdcMessages,
  help: helpMessages,
  reporting: reportingMessages,
  experienceSky: experienceSkyMessages,
  experienceNight: experienceNightMessages,
  experienceLens: experienceLensMessages,
  experienceHorizon: experienceHorizonMessages,
  experiencePixel: experiencePixelMessages,
  experienceRelay: experienceRelayMessages,
} as const);
