import { activityMessages } from "./activity";
import { appMessages } from "./app";
import { commonMessages } from "./common";
import { deviceMessages } from "./devices";
import { dockMessages } from "./dock";
import { feedbackMessages } from "./feedback";
import { homeMessages } from "./home";
import { messagesMessages } from "./messages";
import { onboardingMessages } from "./onboarding";
import { peopleMessages } from "./people";
import { profileMessages } from "./profile";
import { recoveryMessages } from "./recovery";
import { settingsMessages } from "./settings";

export const enCatalog = {
  common: commonMessages,
  app: appMessages,
  onboarding: onboardingMessages,
  people: peopleMessages,
  devices: deviceMessages,
  dock: dockMessages,
  feedback: feedbackMessages,
  home: homeMessages,
  messages: messagesMessages,
  activity: activityMessages,
  settings: settingsMessages,
  profile: profileMessages,
  recovery: recoveryMessages,
} as const;
