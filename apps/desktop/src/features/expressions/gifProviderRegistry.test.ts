import { describe, expect, it } from "vitest";

import { gifProviderById, GIF_PROVIDERS, DEFAULT_GIF_PROVIDER_ID } from "./gifProviderRegistry";

describe("the GIF provider registry", () => {
  it("offers GIPHY as the one default provider", () => {
    expect(GIF_PROVIDERS.map((provider) => provider.id)).toEqual(["giphy"]);
    expect(DEFAULT_GIF_PROVIDER_ID).toBe("giphy");
    expect(gifProviderById("giphy")?.name).toBe("GIPHY");
    expect(gifProviderById("giphy")?.minQuery).toBe(2);
  });

  it("answers null for a provider that is not registered", () => {
    expect(gifProviderById("klipy")).toBeNull();
  });

  it("keeps the two renditions behind the provider's own URL seam", () => {
    const provider = gifProviderById("giphy");
    const gif = {
      id: "abc123",
      title: "A waving crab",
      animatedUrl: "https://media.giphy.com/media/abc123/giphy.gif",
      stillUrl: "https://media.giphy.com/media/abc123/giphy_s.gif",
      width: 480,
      height: 270,
    };
    expect(provider?.toUrl(gif, "animated")).toBe(gif.animatedUrl);
    expect(provider?.toUrl(gif, "still")).toBe(gif.stillUrl);
    expect(provider?.previewUrl(gif, false)).toBeNull();
  });
});
