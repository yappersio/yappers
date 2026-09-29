import { activityMessages } from "./activity";
import { appMessages } from "./app";
import { appearanceMessages } from "./appearance";
import { commandMessages } from "./command";
import { commonMessages } from "./common";
import { createFormsMessages } from "./createForms";
import { deviceMessages } from "./devices";
import { diagnosticsMessages } from "./diagnostics";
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
import { mailboxMessages } from "./mailbox";
import { messagesMessages } from "./messages";
import { networkMessages } from "./network";
import { notificationsMessages } from "./notifications";
import { onboardingMessages } from "./onboarding";
import { peopleMessages } from "./people";
import { presenceMessages } from "./presence";
import { profileMessages } from "./profile";
import { recoveryMessages } from "./recovery";
import { scopedSpacesMessages } from "./scopedSpaces";
import { settingsMessages } from "./settings";
import { shellMessages } from "./shell";
import { shortCodesMessages } from "./shortCodes";
import { spaceAdminMessages } from "./spaceAdmin";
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
  createForms: createFormsMessages,
  voice: voiceMessages,
  mailbox: mailboxMessages,
  network: networkMessages,
  activity: activityMessages,
  settings: settingsMessages,
  notifications: notificationsMessages,
  presence: presenceMessages,
  profile: profileMessages,
  recovery: recoveryMessages,
  appearance: appearanceMessages,
  ui: uiMessages,
  iconPicker: iconPickerMessages,
  viewer: viewerMessages,
  shell: shellMessages,
  spaceAdmin: spaceAdminMessages,
  experienceSky: experienceSkyMessages,
  experienceNight: experienceNightMessages,
  experienceLens: experienceLensMessages,
  experienceHorizon: experienceHorizonMessages,
  experiencePixel: experiencePixelMessages,
  experienceRelay: experienceRelayMessages,
};
