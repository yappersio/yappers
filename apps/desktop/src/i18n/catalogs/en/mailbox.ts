import { commandErrorMessage } from "../../commandErrors";
// Catalog for the settings page's mailbox section (plan slice M07i, owner
// decision 58): which mailbox the account's HubCard names, what is in use
// now and why it differs from the choice, the refusals a change meets, and
// the test of a pasted route (test round 1, T39).

import type {
  MailboxTestError,
} from "../../../bridge/mailboxSettingsBridge";
import type { MailboxRouteTextError } from "../../../features/settings/mailboxSettingsModel";

export const mailboxMessages = {
  setupStatus: "Setup",
  setUp: "Set up",
  deliveryHealth: "Offline delivery",
  health: {
    unknown: "Not checked yet",
    healthy: "Available",
    degraded: "Delivery may take longer",
    unavailable: "Unavailable right now",
  },
  section: "Mailbox",
  title: "Mailbox",
  description:
    "Holds your messages while Yappers is closed.",
  choicesLabel: "Choose your mailbox",
  operator: "Yappers mailbox",
  recommended: "Recommended",
  operatorHint:
    "Use the mailbox providers configured for this build.",
  operatorUnavailable: "The Yappers mailbox isn't set up for this app yet.",
  custom: "A custom mailbox",
  customHint:
    "Use a mailbox provider you trust. Paste its configuration.",
  routeLabel: "Mailbox configuration (JSON)",
  routeHint:
    "The configuration file your mailbox provider shares.",
  routeError: (error: MailboxRouteTextError): string => {
    switch (error) {
      case "empty":
        return "Paste the mailbox route first.";
      case "too_large":
        return "This route is too large to be a mailbox route.";
      case "not_json":
        return "This isn't valid JSON. Paste the route exactly as you received it.";
      case "shape":
        return "This isn't a mailbox route. Paste the file you were given as is.";
    }
  },
  test: "Test",
  testing: "Testing...",
  answered: (time: string) => `The mailbox answered in ${time} ms.`,
  testFailed: (error: MailboxTestError, code?: string): string => commandErrorMessage("en", code ?? "mailbox_test_" + error, "mailbox.testFailed"),
  checking: "Applying mailbox configuration...",
  apply: "Apply",
  applied: "Mailbox settings applied.",
  inUse: "Configured mailboxes",
  notSetUp: "Not set up yet",
  setupPending: "Mailbox setup has not completed. Keep the app online to retry.",
  configurationUnavailable: "Some configured mailboxes are unavailable.",
  loadError: "Mailbox settings couldn't be loaded.",
  refusal: (code: string, graceEnds: string | null): string => commandErrorMessage("en", code, "mailbox.refusal", graceEnds),
} as const;
