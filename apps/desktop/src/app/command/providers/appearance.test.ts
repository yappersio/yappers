import { describe, expect, it } from "vitest";

import type { CommandCopy, CommandProviderContext } from "../types";
import { appearanceProvider } from "./appearance";

const context: CommandProviderContext = {
  sourceRevision: 1,
  accountId: "account-a",
  contacts: [],
  devices: [],
  deviceName: () => "",
  recentActivity: [],
  providerActivity: [],
  spaces: [],
  channels: [],
  voice: null,
  appearance: {
    current: "night",
    names: { sky: "Open Sky", night: "Night Transit", lens: "Aperture", horizon: "Horizon", pixel: "Pixel City", relay: "Relay", terminal: "Threshold" },
  },
};

const copy = {
  appearance: { switchTo: (name: string) => `Switch to ${name}`, subtitle: "Experience", keywords: ["theme"] },
} as unknown as CommandCopy;

describe("experiences in the palette", () => {
  it("offers every experience but the one on screen, by its proper name", () => {
    const results = appearanceProvider.collect(context, copy);
    expect(results.map((result) => result.title)).toEqual([
      "Switch to Open Sky",
      "Switch to Aperture",
      "Switch to Horizon",
      "Switch to Pixel City",
      "Switch to Relay",
      "Switch to Threshold",
    ]);
    expect(results.find((result) => result.id === "appearance:relay")?.intent).toEqual({
      kind: "switch-experience",
      experience: "relay",
    });
    expect(results.every((result) => result.group === "appearance" && !result.safeRecentDestination)).toBe(true);
  });
});
