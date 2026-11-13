import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart, parseMarkup, textContent } from "../../test/markup";

import { LiveBadge } from "./LiveBadge";
import type { LiveBadgeMode } from "./liveBadgeModel";

function badge(mode: LiveBadgeMode, locale: "en" | "tr" = "en", size: "sm" | "md" = "sm") {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <LiveBadge name="Aiko Tanaka" mode={mode} size={size} onWatch={() => {}} />
    </I18nProvider>,
  );
}

describe("LiveBadge", () => {
  it("is one button that watches, named for the person", () => {
    const html = badge("watch");
    const button = byRole(html, "button", "Watch Aiko Tanaka's screen");
    expect(button).not.toBeNull();
    expect(button?.attrs["aria-busy"]).toBeUndefined();
    expect(button?.attrs["data-mode"]).toBe("watch");
    expect(html).toContain("Live");
    expect(html).toContain("Watch");
  });

  it("marks the small size for a row and the medium one for a tile", () => {
    expect(byRole(badge("watch", "en", "sm"), "button")?.attrs["data-size"]).toBe("sm");
    expect(byRole(badge("watch", "en", "md"), "button")?.attrs["data-size"]).toBe("md");
  });

  it("shows a stream being reached as busy, still one button that keeps its place", () => {
    const button = byRole(badge("pending"), "button", "Watch Aiko Tanaka's screen");
    expect(button?.attrs["aria-busy"]).toBe("true");
    expect(button?.attrs["aria-disabled"]).toBe("true");
    expect("disabled" in (button?.attrs ?? {})).toBe(false);
  });

  it("is only a sign for someone who is live and cannot be watched: the reader's own share, a blocked person", () => {
    const html = badge("static");
    expect(byRole(html, "button")).toBeNull();
    expect(byRole(html, "img", "Aiko Tanaka is live")).not.toBeNull();
    expect(hasPart(html, "live-badge", "dot")).toBe(true);
  });

  it("takes another name for the sign where the person's name does not fit", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <LiveBadge name="" label="You're sharing" mode="static" />
      </I18nProvider>,
    );
    expect(byRole(html, "img", "You're sharing")).not.toBeNull();
    expect(textContent(parseMarkup(html))).toContain("You're sharing");
  });

  it("is a sign of the stream that is watched", () => {
    const html = badge("watching");
    expect(byRole(html, "button")).toBeNull();
    expect(byRole(html, "img", "Watching Aiko Tanaka")).not.toBeNull();
    expect(hasPart(html, "live-badge", "eye")).toBe(true);
  });

  it("keeps only its dot in a compact row, with the words in the tooltip and accessible name", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <LiveBadge name="Aiko Tanaka" mode="watch" compact onWatch={() => {}} />
      </I18nProvider>,
    );
    const button = byRole(html, "button", "Watch Aiko Tanaka's screen");
    expect(button).not.toBeNull();
    expect(button?.attrs["data-compact"]).toBe("");
    expect(hasPart(html, "live-badge", "dot")).toBe(true);
    expect(hasPart(html, "live-badge", "label")).toBe(false);
    expect(html).not.toContain(">Live<");
    expect(html).not.toContain(">Watch<");
  });

  it("is written in Turkish when the app is", () => {
    const html = badge("watch", "tr");
    const name = "Aiko Tanaka ki\u015fisinin ekran\u0131n\u0131 izle";
    expect(byRole(html, "button", name)).not.toBeNull();
    expect(html).toContain("Canl\u0131");
    expect(html).toContain("\u0130zle");
  });
});
