import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { GifCard } from "./GifCard";

// GIPHY is hidden (`GIPHY_ENABLED`): a received GIF loads nothing and, as
// review M9 asks of the private placeholder, never shows the sender's title.
describe("a received GIF while GIPHY is hidden", () => {
  it("shows the localized unavailable label, no GIPHY image and not the sender's title", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <GifCard
          messageId="m1"
          gif={{
            id: "abc123",
            title: "a blocked phrase",
            animatedUrl: "https://media.giphy.com/media/abc123/giphy.gif",
            stillUrl: "https://media.giphy.com/media/abc123/giphy_s.gif",
            width: 480,
            height: 270,
          }}
        />
      </I18nProvider>,
    );
    expect(html).toContain('data-state="invalid"');
    expect(html).toContain("GIF unavailable");
    expect(html).not.toContain("giphy.com");
    expect(html).not.toContain("<img");
    expect(html).not.toContain("a blocked phrase");
  });
});
