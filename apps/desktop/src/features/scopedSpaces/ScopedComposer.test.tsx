import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";

import { ScopedComposer } from "./ScopedComposer";

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);

function render(readOnly: boolean) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ScopedComposer
        spaceId={SPACE_ID}
        channelId={CHANNEL_ID}
        channelName="news"
        readOnly={readOnly}
      />
    </I18nProvider>,
  );
}

function count(html: string, text: string): number {
  return html.split(text).length - 1;
}

// ADR 0055 plan slice S36c.
describe("ScopedComposer", () => {
  it("disables every control in a read-only channel and says why", () => {
    const html = render(true);
    expect(html).toContain('data-read-only="true"');
    expect(html).toContain("You can read this channel but not post in it.");
    // The text field is natively disabled; the attach button and Send are
    // HubButtons, which stay focusable and use aria-disabled (design-system 6.7).
    expect(count(html, 'disabled=""')).toBe(1);
    expect(count(html, 'aria-disabled="true"')).toBe(2);
    const input = html.split("<input")[1]?.split(">")[0] ?? "";
    expect(input).toContain('disabled=""');
    expect(input).toContain("aria-describedby=");
    expect(html).toContain('placeholder="Message #news"');
  });

  it("leaves a read-write channel's composer as it was", () => {
    const html = render(false);
    expect(html).not.toContain("data-read-only");
    expect(html).not.toContain("You can read this channel but not post in it.");
    const input = html.split("<input")[1]?.split(">")[0] ?? "";
    expect(input).not.toContain('disabled=""');
    expect(input).not.toContain("aria-describedby=");
  });
});
