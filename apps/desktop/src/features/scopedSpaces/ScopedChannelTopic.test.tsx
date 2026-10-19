import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart, textContent } from "../../test/markup";

import {
  ScopedChannelTopic,
  scopedTopicNeedsExpanding,
  scopedTopicOneLine,
} from "./ScopedChannelTopic";

function render(topic: string, locale: "en" | "tr" = "en") {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ScopedChannelTopic channelName="general" topic={topic} />
    </I18nProvider>,
  );
}

describe("scopedTopicOneLine", () => {
  it("folds line breaks into single spaces, whatever surrounds them", () => {
    expect(scopedTopicOneLine("Where we go\nand when")).toBe("Where we go and when");
    expect(scopedTopicOneLine("one \n\n two\n")).toBe("one two ");
    expect(scopedTopicOneLine("plain")).toBe("plain");
  });
});

describe("scopedTopicNeedsExpanding", () => {
  it("does for a topic that runs past the header or holds a line break, and not otherwise", () => {
    expect(scopedTopicNeedsExpanding("Plans", false)).toBe(false);
    expect(scopedTopicNeedsExpanding("Plans", true)).toBe(true);
    expect(scopedTopicNeedsExpanding("Where we go\nand when", false)).toBe(true);
  });
});

describe("ScopedChannelTopic", () => {
  it("shows a topic that fits as plain text under the name, not as a control", () => {
    const html = render("Trip plans");
    expect(hasPart(html, "channel-header", "topic")).toBe(true);
    expect(html).toContain("Trip plans");
    expect(html).not.toContain("<button");
    expect(html).not.toContain("data-expandable");
  });

  it("opens a topic with line breaks in full: a button that names what it does", () => {
    const html = render("Where we go\nand when");
    const button = byRole(html, "button", "Where we go and when. Show the full topic");
    expect(button).not.toBeNull();
    expect(button?.attrs["aria-haspopup"]).toBe("dialog");
    expect(button?.attrs["data-expandable"]).toBe("");
    // The header shows it on one line.
    expect(textContent(button!)).toBe("Where we go and when");
  });

  it("marks a topic as user text", () => {
    expect(render("Sabah 09:00'da buluşuyoruz\nSaat 10'da kalkış")).toContain("data-user-text=");
  });

  it("speaks Turkish around the topic", () => {
    const html = render("Gezi planı\nTarihler", "tr");
    expect(byRole(html, "button", "Gezi planı Tarihler. Konunun tamamını göster")).not.toBeNull();
  });
});
