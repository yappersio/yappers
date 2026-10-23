import { describe, expect, it } from "vitest";
import { deviceMessages } from "./devices";
import { platformVaultErrorMessage } from "./feedback";
import { messagesMessages } from "./messages";
import { onboardingMessages } from "./onboarding";
import { peopleMessages } from "./people";
import { profileMessages } from "./profile";
import { scopedSpacesMessages } from "./scopedSpaces";

const cases = [
  [
    "platform_vault_unavailable",
    "Your system's key store is locked.",
  ],
  [
    "platform_vault_access_failed",
    "Your system's key store couldn't be opened.",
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
      scopedSpacesMessages.errorMessage(code),
    ];

    expect(platformVaultErrorMessage(code)).toContain(copy);
    expect(messages).toHaveLength(11);
    for (const message of messages) expect(message).toContain(copy);
  });

  it("leaves unrelated codes to the central generic message with its detail code", () => {
    expect(platformVaultErrorMessage("backend_unavailable")).toBeNull();
    expect(profileMessages.saveFailed("backend_unavailable")).toContain("Detail code: backend_unavailable");
  });
});
