import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";

import { REJECTION_SHOWN_MS, ScopedChannelSearchField } from "./ScopedChannelSearchField";

const SPACE = "a".repeat(64);
const CHANNEL = "b".repeat(64);

function render(open: boolean) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ScopedChannelSearchField
        spaceId={SPACE}
        channelId={CHANNEL}
        channelName="general"
        open={open}
        onOpenChange={() => {}}
        onSubmitted={() => {}}
        onEnterResults={() => {}}
      />
    </I18nProvider>,
  );
}

// Decision 2026-10-03: a rejected query's message ("Enter a search query.") hung below the field,
// clipped under the header's neighbours. It now shows in the tooltip layer, and the field keeps
// only a visually hidden status for assistive technology, which takes no box below the field.
describe("the channel search field's rejection message", () => {
  it("keeps the field's own status line out of the layout, still named by the input", () => {
    const html = render(true);
    const status = html.match(/<span[^>]*role="status"[^>]*>/u)?.[0] ?? "";
    expect(status).toContain('class="hub-visually-hidden"');
    const id = status.match(/id="([^"]+)"/u)?.[1];
    expect(id).toBeDefined();
    expect(html).toContain(`aria-describedby="${id}"`);
  });

  it("goes away on its own after a few seconds", () => {
    expect(REJECTION_SHOWN_MS).toBeGreaterThanOrEqual(3000);
    expect(REJECTION_SHOWN_MS).toBeLessThanOrEqual(6000);
  });
});
