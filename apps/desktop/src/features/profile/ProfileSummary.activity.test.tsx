import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { ProfileSummary } from "./ProfileSummary";

function render(activity: string | null) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ProfileSummary
        scope="person-card"
        accountId={"a".repeat(64)}
        name="Aiko"
        presence="online"
        status="Online"
        activity={activity}
        about={null}
        aboutLabel="About"
        banner={null}
      />
    </I18nProvider>,
  );
}

describe("the profile card's activity line", () => {
  it("draws the shared activity under the status", () => {
    const html = render("Playing Counter-Strike 2");
    expect(html).toContain("Online");
    expect(html).toContain("Playing Counter-Strike 2");
    expect(html.indexOf("Playing Counter-Strike 2")).toBeGreaterThan(html.indexOf("Online"));
    expect(html).toContain('data-part="activity"');
  });

  it.each(["In Google Chrome", "Listening to Song", "Playing Counter-Strike 2"])(
    "renders %s without an empty corner badge or app image",
    (label) => {
      const html = render(label);
      expect(html).toContain(label);
      expect(html).not.toContain('data-part="presence"');
      expect(html).not.toContain("<img");
    },
  );

  it("draws nothing when nothing is shared", () => {
    const html = render(null);
    expect(html).not.toContain('data-part="activity"');
    expect(html).toContain('data-part="presence"');
  });
});
