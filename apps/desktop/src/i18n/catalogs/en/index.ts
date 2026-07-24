import { activityMessages } from "./activity";
import { appMessages } from "./app";
import { commonMessages } from "./common";
import { deviceMessages } from "./devices";
import { onboardingMessages } from "./onboarding";
import { peopleMessages } from "./people";
import { profileMessages } from "./profile";
import { settingsMessages } from "./settings";

export const enCatalog = {
  common: commonMessages,
  app: appMessages,
  onboarding: onboardingMessages,
  people: peopleMessages,
  devices: deviceMessages,
  activity: activityMessages,
  settings: settingsMessages,
  profile: profileMessages,
} as const;
