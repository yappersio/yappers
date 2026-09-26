import { describe, expect, it } from "vitest";

import { appMessages } from "../../i18n/catalogs/en/app";
import { shellMessages } from "../../i18n/catalogs/en/shell";
import { coarseNetworkState } from "./GlobalStatusEdge";

describe("coarse network status", () => {
  it("names ready as local service state without peer or delivery claims", () => {
    expect(coarseNetworkState("ready")).toEqual({
      tone: "running",
      title: "networkServiceRunning",
      detail: "peerPresenceNotInferred",
    });
    const descriptor = coarseNetworkState("ready");
    expect(
      `${appMessages[descriptor.title]} ${appMessages[descriptor.detail]}`,
    ).not.toMatch(/peer online|healthy|synced|delivered|connected/i);
  });

  it.each([
    ["starting", "networkServiceStarting"],
    ["waiting_for_account", "networkWaitingForAccount"],
    ["unconfigured", "networkNotConfigured"],
    ["error", "networkServiceError"],
    ["stopped", "networkServiceStopped"],
  ] as const)("maps %s to its exact backend state", (state, title) => {
    expect(coarseNetworkState(state)).toEqual(
      expect.objectContaining({ title }),
    );
  });

  it("runs only for a ready network, the one state the status pill calls online", () => {
    const states = ["ready", "starting", "waiting_for_account", "unconfigured", "error", "stopped"] as const;
    expect(states.filter((state) => coarseNetworkState(state).tone === "running")).toEqual(["ready"]);
  });

  it("keeps the status pill's words to what the backend reports", () => {
    const words = Object.values(shellMessages.status).filter((value) => typeof value === "string");
    for (const word of words) {
      expect(word).not.toMatch(/peers? online|healthy|synced|delivered|connected to/i);
    }
  });
});
