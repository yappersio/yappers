import { describe, expect, it } from "vitest";
import { deviceMessages } from "./devices";
import { platformVaultErrorMessage } from "./feedback";
import { messagesMessages } from "./messages";
import { onboardingMessages } from "./onboarding";
import { peopleMessages } from "./people";
import { profileMessages } from "./profile";
import { spacesMessages } from "./spaces";

const cases = [
  [
    "platform_vault_unavailable",
    "The operating-system key vault is unavailable.",
  ],
  [
    "platform_vault_access_failed",
    "The operating-system key vault could not be accessed.",
  ],
] as const;

describe("platform vault error copy", () => {
  it.each(cases)("keeps %s actionable across command surfaces", (code, copy) => {
    const messages = [
      deviceMessages.error(code),
      onboardingMessages.error(code),
      messagesMessages.sendFailed(code),
      messagesMessages.controlFailed(code),
      messagesMessages.historyFailed(code),
      messagesMessages.historyRefreshFailed(code),
      messagesMessages.olderFailed(code),
      peopleMessages.error(code),
      peopleMessages.relationshipError(code),
      profileMessages.saveFailed(code),
      spacesMessages.categoryMutationFailed(code),
      spacesMessages.avatarFailed(code),
      spacesMessages.messageActionFailed(code),
      spacesMessages.sendFailed(code),
      spacesMessages.memberActionFailed(code),
      spacesMessages.lifecycleFailed(code),
    ];

    expect(platformVaultErrorMessage(code)).toContain(copy);
    expect(messages).toHaveLength(16);
    for (const message of messages) expect(message).toContain(copy);
  });

  it("leaves unrelated error codes to each surface fallback", () => {
    expect(platformVaultErrorMessage("backend_unavailable")).toBeNull();
    expect(profileMessages.saveFailed("backend_unavailable")).toBe(
      "Profile could not be saved.",
    );
  });
});
