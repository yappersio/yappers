import { describe, expect, it } from "vitest";

import { networkPhase, showsNetworkLoader, waitsForNetwork } from "./networkPhase";

describe("networkPhase", () => {
  it("is connecting until the network runs, the cold start's first stopped snapshot included", () => {
    expect(networkPhase(null)).toBe("connecting");
    expect(networkPhase("stopped")).toBe("connecting");
    expect(networkPhase("waiting_for_account")).toBe("connecting");
    expect(networkPhase("starting")).toBe("connecting");
  });

  it("is ready while it runs and down once it failed or has no network", () => {
    expect(networkPhase("ready")).toBe("ready");
    expect(networkPhase("error")).toBe("down");
    expect(networkPhase("unconfigured")).toBe("down");
  });
});

describe("showsNetworkLoader", () => {
  it("shows the loader while a task works, whatever the network", () => {
    for (const network of ["connecting", "ready", "down"] as const) {
      expect(showsNetworkLoader(network, { phase: "loading" })).toBe(true);
    }
  });

  it("turns a not-running refusal into the loader only while the network starts", () => {
    expect(waitsForNetwork("friend_network_unavailable")).toBe(true);
    expect(waitsForNetwork("scoped_network_unavailable")).toBe(true);
    const refusal = { phase: "failed", errorCode: "friend_network_unavailable" } as const;
    expect(showsNetworkLoader("connecting", refusal)).toBe(true);
    expect(showsNetworkLoader("ready", refusal)).toBe(false);
    expect(showsNetworkLoader("down", refusal)).toBe(false);
  });

  it("keeps every other failure an error, even while the network starts", () => {
    expect(waitsForNetwork("short_code_failed")).toBe(false);
    expect(showsNetworkLoader("connecting", { phase: "failed", errorCode: "short_code_failed" })).toBe(
      false,
    );
  });
});
