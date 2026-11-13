import { describe, expect, it } from "vitest";

import { readProductLocationAccount } from "../router/routeDescriptors";
import { SPACE_ACTION_STATE_KEY, SPACE_INTENT_STATE_KEY, readSpaceAction, readSpaceIntent, spaceActionLocationState, spaceIntentLocationState } from "./spaceIntents";

describe("Space intents", () => {
  it("carries the intent next to the account binding", () => {
    const state = spaceIntentLocationState("account-a", "join");
    expect(state).toEqual({ accountId: "account-a", [SPACE_INTENT_STATE_KEY]: "join" });
    expect(readProductLocationAccount(state)).toBe("account-a");
    expect(readSpaceIntent(state)).toBe("join");
    expect(readSpaceIntent(spaceIntentLocationState("account-a", "create"))).toBe("create");
  });

  it("reads nothing else as an intent", () => {
    expect(readSpaceIntent(null)).toBeNull();
    expect(readSpaceIntent({ accountId: "account-a" })).toBeNull();
    expect(readSpaceIntent({ spaceIntent: "delete" })).toBeNull();
    expect(readSpaceIntent({ spaceIntent: 1 })).toBeNull();
    expect(readSpaceIntent("create")).toBeNull();
  });

  it("carries a Space menu's action next to the account binding", () => {
    const state = spaceActionLocationState("account-a", "settings");
    expect(state).toEqual({ accountId: "account-a", [SPACE_ACTION_STATE_KEY]: "settings" });
    expect(readProductLocationAccount(state)).toBe("account-a");
    expect(readSpaceAction(state)).toBe("settings");
    expect(readSpaceAction(spaceActionLocationState("account-a", "invite"))).toBe("invite");
  });

  it("reads nothing else as a Space action", () => {
    expect(readSpaceAction(null)).toBeNull();
    expect(readSpaceAction({ accountId: "account-a" })).toBeNull();
    expect(readSpaceAction({ spaceAction: "leave" })).toBeNull();
    expect(readSpaceAction({ spaceAction: 1 })).toBeNull();
    expect(readSpaceAction("settings")).toBeNull();
  });
});
