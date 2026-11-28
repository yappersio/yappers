import { describe, expect, it } from "vitest";

import type { ContactSnapshot } from "../../bridge/backend";
import { enCatalog } from "../../i18n/catalogs/en";
import {
  activateKnownContactProfiles,
  contactWithKnownProfile,
  knownContactProfile,
  rememberContactProfile,
  rememberContactProfiles,
} from "./knownContactProfiles";
import { contactDisplayName, friendName } from "./personName";

const PEER = "a".repeat(64);
const OTHER = "b".repeat(64);

function contact(state: ContactSnapshot["state"], displayName: string | null, accountId = PEER): ContactSnapshot {
  return {
    accountId,
    state,
    requestId: state === "pending" ? "request-1" : null,
    profile: displayName === null ? null : {
      displayName, about: null, status: null, hasAvatar: false, photoHash: null, banner: null, automated: false,
      revision: state === "pending" ? null : 3,
    },
    canAccept: false,
    canIgnore: false,
    canBlock: true,
  };
}

describe("the last known contact profile", () => {
  it("keeps a pending request's name on the accepted contact until its card arrives", () => {
    activateKnownContactProfiles("account-a");
    rememberContactProfile("account-a", contact("pending", "Aiko Tanaka"));
    const accepted = contact("accepted", null);
    expect(knownContactProfile(PEER)?.displayName).toBe("Aiko Tanaka");
    expect(contactWithKnownProfile(accepted).profile?.displayName).toBe("Aiko Tanaka");
    expect(friendName(accepted, enCatalog)).toBe("Aiko Tanaka");
    expect(contactDisplayName(accepted, new Map(), enCatalog)).toBe("Aiko Tanaka");
  });

  it("lets the canonical card win once it arrives", () => {
    activateKnownContactProfiles("account-a");
    rememberContactProfile("account-a", contact("pending", "Old Name"));
    const accepted = contact("accepted", "New Name");
    expect(contactWithKnownProfile(accepted).profile?.displayName).toBe("New Name");
    expect(contactDisplayName(accepted, new Map([[PEER, "Member Name"]]), enCatalog)).toBe("New Name");
  });

  it("does not let a request preview replace a full profile card", () => {
    activateKnownContactProfiles("account-a");
    rememberContactProfile("account-a", contact("accepted", "Full Name"));
    rememberContactProfile("account-a", contact("pending", "Preview Name"));
    expect(knownContactProfile(PEER)?.displayName).toBe("Full Name");
  });

  it("starts clean when another account takes the session", () => {
    activateKnownContactProfiles("account-a");
    rememberContactProfiles("account-a", [contact("pending", "Aiko", PEER), contact("pending", "Kenji", OTHER)]);
    activateKnownContactProfiles("account-b");
    expect(knownContactProfile(PEER)).toBeNull();
    expect(knownContactProfile(OTHER)).toBeNull();
  });
});
