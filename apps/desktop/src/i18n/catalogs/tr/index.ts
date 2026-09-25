import { activityMessages } from "./activity";
import { appMessages } from "./app";
import { commonMessages } from "./common";
import { commandMessages } from "./command";
import { deviceMessages } from "./devices";
import { dockMessages } from "./dock";
import { feedbackMessages } from "./feedback";
import { homeMessages } from "./home";
import { mailboxMessages } from "./mailbox";
import { messagesMessages } from "./messages";
import { networkMessages } from "./network";
import { onboardingMessages } from "./onboarding";
import { peopleMessages } from "./people";
import { profileMessages } from "./profile";
import { recoveryMessages } from "./recovery";
import { scopedSpacesMessages } from "./scopedSpaces";
import { settingsMessages } from "./settings";
import { voiceMessages } from "./voice";
import type { MessageCatalog } from "../../types";

export const trCatalog: MessageCatalog = {
  common: commonMessages,
  command: commandMessages,
  app: appMessages,
  onboarding: onboardingMessages,
  people: peopleMessages,
  devices: deviceMessages,
  dock: dockMessages,
  feedback: feedbackMessages,
  home: homeMessages,
  messages: messagesMessages,
  scopedSpaces: scopedSpacesMessages,
  voice: voiceMessages,
  mailbox: mailboxMessages,
  network: networkMessages,
  activity: activityMessages,
  settings: settingsMessages,
  profile: profileMessages,
  recovery: recoveryMessages,
};
