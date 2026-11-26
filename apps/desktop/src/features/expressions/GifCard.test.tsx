import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { GifCard } from "./GifCard";

// Review M9: in private mode the placeholder never shows the sender's GIF
// title, which is free text the word filter cannot vouch for there.
describe("the private-mode GIF placeholder", () => {
  it("shows the localized GIF label, not the sender's title", () => {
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
    expect(html).toContain('data-state="private"');
    expect(html).not.toContain("a blocked phrase");
  });
});
