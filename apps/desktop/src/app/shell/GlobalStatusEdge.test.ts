import { describe, expect, it } from "vitest";

import { appMessages } from "../../i18n/catalogs/en/app";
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
});
