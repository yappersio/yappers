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
  signup: {
    label: "Setting up your mailbox",
    progress: "Setting up your mailbox… The first connection can take a little longer while your device does a small security check.",
    busy: "The mailbox is busy, this may take a minute.",
  },
  section: "Mailbox",
  title: "Mailbox",
  description:
    "Keeps messages while Yappers is closed.",
  choicesLabel: "Choose your mailbox",
  operator: "Yappers mailbox",
  recommended: "Recommended",
  custom: "A custom mailbox",
  routeLabel: "Mailbox configuration (JSON)",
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
  notSetUp: "Not set up yet",
  setupPending: "Mailbox setup has not completed. Keep the app online to retry.",
  loadError: "Mailbox settings couldn't be loaded.",
  refusal: (code: string, graceEnds: string | null): string => commandErrorMessage("en", code, "mailbox.refusal", graceEnds),
  switch: {
    advanced: "Advanced",
    change: "Change mailbox",
    account: "Your account ID",
    copy: "Copy account ID",
    copied: "Account ID copied",
    choices: "Use",
    operator: "Yappers mailboxes",
    custom: "My server",
    mixed: "My server + one Yappers mailbox",
    recommend: "Recommended for a home server. You choose.",
    main: "Open this on your main device to change your mailbox.",
    route: "Paste server link or mailbox configuration",
    check: "Check mailbox",
    checking: "Checking…",
    review: "Review change",
    probe: "The check may create an allocation and a temporary encrypted test. It does not notify friends.",
    labels: ["Server identity", "Server response", "Account allowed", "Account accepted", "Test saved", "Test read back"],
    passed: "Passed",
    failed: "Failed",
    pending: "Not checked",
    checked: "Checked",
    invalid: "Paste one server's link or configuration.",
    summary: "Your friends will be told to leave new messages in your new mailbox. Your phone notifications will come through it. A wrong or unreliable mailbox can stop messages from reaching you. If your only mailbox is down, friends' messages wait until it is back or you are both online.",
    phrase: "I know what I'm doing",
    prompt: "Type the phrase to confirm this change.",
    confirm: "Confirm mailbox change",
    requested: "Change requested. Devices that are offline remain pending.",
    error: "The change could not continue. Check the mailbox again.",
    devicesPending: "devices pending. Open Yappers on them to continue.",
    reasons: {
      account_not_allowed: "This mailbox does not allow your account. Add your account ID to its allowlist, then check again.",
      full: "The mailbox is full.",
      identity: "The server key does not match this configuration.",
      check_failed: "The mailbox check failed.",
      check_too_soon: "Wait a minute before checking this mailbox again.",
    },
    failures: ["The server key does not match this configuration.", "The mailbox did not answer.", "This mailbox does not allow your account.", "The server refused an allocation for your account.", "The mailbox did not save the test.", "The saved test could not be read back."],
  },
} as const;
