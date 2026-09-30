import { activityMessages } from "./activity";
import { appMessages } from "./app";
import { appearanceMessages } from "./appearance";
import { callsMessages } from "./calls";
import { commandMessages } from "./command";
import { commonMessages } from "./common";
import { createFormsMessages } from "./createForms";
import { deviceMessages } from "./devices";
import { diagnosticsMessages } from "./diagnostics";
import { dmFilesMessages } from "./dmFiles";
import { dockMessages } from "./dock";
import { experienceHorizonMessages } from "./experienceHorizon";
import { experienceLensMessages } from "./experienceLens";
import { experienceNightMessages } from "./experienceNight";
import { experiencePixelMessages } from "./experiencePixel";
import { experienceRelayMessages } from "./experienceRelay";
import { experienceSkyMessages } from "./experienceSky";
import { feedbackMessages } from "./feedback";
import { homeMessages } from "./home";
import { iconPickerMessages } from "./iconPicker";
import { inviteFlowMessages } from "./inviteFlow";
import { lockMessages } from "./lock";
import { mailboxMessages } from "./mailbox";
import { messagesMessages } from "./messages";
import { networkMessages } from "./network";
import { notificationsMessages } from "./notifications";
import { onboardingMessages } from "./onboarding";
import { peopleMessages } from "./people";
import { photosMessages } from "./photos";
import { presenceMessages } from "./presence";
import { profileMessages } from "./profile";
import { recoveryMessages } from "./recovery";
import { roleLooksMessages } from "./roleLooks";
import { scopedSpacesMessages } from "./scopedSpaces";
import { settingsMessages } from "./settings";
import { sharedContentMessages } from "./sharedContent";
import { shellMessages } from "./shell";
import { shortCodesMessages } from "./shortCodes";
import { spaceAdminMessages } from "./spaceAdmin";
import { spaceManageMessages } from "./spaceManage";
import { uiMessages } from "./ui";
import { viewerMessages } from "./viewer";
import { voiceMessages } from "./voice";
import type { MessageCatalog } from "../../types";

export const trCatalog: MessageCatalog = {
  common: commonMessages,
  command: commandMessages,
  app: appMessages,
  onboarding: onboardingMessages,
  people: peopleMessages,
  shortCodes: shortCodesMessages,
  devices: deviceMessages,
  diagnostics: diagnosticsMessages,
  dock: dockMessages,
  feedback: feedbackMessages,
  home: homeMessages,
  messages: messagesMessages,
  scopedSpaces: scopedSpacesMessages,
  dmFiles: dmFilesMessages,
  sharedContent: sharedContentMessages,
  roleLooks: roleLooksMessages,
  createForms: createFormsMessages,
  voice: voiceMessages,
  calls: callsMessages,
  mailbox: mailboxMessages,
  network: networkMessages,
  activity: activityMessages,
  settings: settingsMessages,
  lock: lockMessages,
  notifications: notificationsMessages,
  photos: photosMessages,
  presence: presenceMessages,
  profile: profileMessages,
  recovery: recoveryMessages,
  appearance: appearanceMessages,
  ui: uiMessages,
  iconPicker: iconPickerMessages,
  inviteFlow: inviteFlowMessages,
  viewer: viewerMessages,
  shell: shellMessages,
  spaceAdmin: spaceAdminMessages,
  spaceManage: spaceManageMessages,
  experienceSky: experienceSkyMessages,
  experienceNight: experienceNightMessages,
  experienceLens: experienceLensMessages,
  experienceHorizon: experienceHorizonMessages,
  experiencePixel: experiencePixelMessages,
  experienceRelay: experienceRelayMessages,
};
