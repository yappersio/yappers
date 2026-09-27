// Zustand v5's `useStore` reports `getInitialState()` as its
// `useSyncExternalStore` server snapshot (the same limitation
// features/scopedSpaces/ScopedSpacesRoute.test.tsx documents), so
// `renderToStaticMarkup` never observes anything the query adapter would
// load into `activityStore`. This is therefore tested for what does not
// depend on seeded store content: the filters, the header and its network
// status, the first-paint phase (no skeleton before 150 ms, design-system
// 10.1) and the pagination controls' initial state. The loaded stream, its
// filters actually narrowing it, and selecting an item into its details need
// a real browser; kept in the scratchpad for the reviewers.

import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart } from "../../test/markup";
import { ActivityRoute } from "./ActivityRoute";

function render(locale: "en" | "tr" = "en") {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ActivityRoute revision={1} contacts={[]} networkState="ready" />
    </I18nProvider>,
  );
}

describe("ActivityRoute", () => {
  it("renders the filters, the header and the network status on first paint", () => {
    const html = render();
    expect(hasPart(html, "activity-filters", "root")).toBe(true);
    expect(hasPart(html, "activity-header", "root")).toBe(true);
    expect(html).toContain("Local network service is running");
    expect(hasPart(html, "activity-traffic", "root")).toBe(true);
  });

  it("shows neither the stream skeleton nor a stale empty state before the query answers", () => {
    const html = render();
    // The skeleton waits 150 ms (design-system 10.1); the first markup shows nothing yet.
    expect(html).not.toContain("activity-stream-skeleton");
    expect(html).not.toContain("No activity yet.");
  });

  it("starts pagination at page 1 with both controls at their edge state", () => {
    const html = render();
    expect(html).toContain("Page 1");
    const previous = byRole(html, "button", "Previous");
    const next = byRole(html, "button", "Next");
    expect(previous?.attrs["aria-disabled"]).toBe("true");
    expect(next?.attrs["aria-disabled"]).toBe("true");
  });

  it("offers every direction, kind and state filter plus Clear filters, disabled until changed", () => {
    const html = render();
    expect(byRole(html, "combobox", "Direction")).not.toBeNull();
    expect(byRole(html, "combobox", "Kind")).not.toBeNull();
    expect(byRole(html, "combobox", "State")).not.toBeNull();
    expect(byRole(html, "checkbox", "Needs attention")).not.toBeNull();
    expect(byRole(html, "button", "Clear filters")?.attrs["aria-disabled"]).toBe("true");
  });

  it("speaks Turkish", () => {
    const html = render("tr");
    expect(html).toContain("T\u00fcm a\u011f etkinli\u011fi");
  });
});
