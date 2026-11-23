import { renderToStaticMarkup } from "react-dom/server";
import { expect, it, vi } from "vitest";

import { shellMessages as enShell } from "../../i18n/catalogs/en/shell";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";
import { HeaderDownloads } from "./HeaderDownloads";
import { HeaderActivityToggle, HeaderSearch } from "./TitleStrip";

vi.mock("../../features/downloads/DownloadsWindow", () => ({ DownloadsWindow: () => null }));
vi.mock("../../features/downloads/downloadsWindowStore", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../features/downloads/downloadsWindowStore")>();
  return { ...actual, useListedDownloads: () => [{ state: "done" }] };
});

function topBar(hidden: boolean): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <div>
        <HeaderSearch />
        <HeaderDownloads accountId="account-a" />
        <HeaderActivityToggle shown={false} docked={false} onToggle={() => undefined} hidden={hidden} />
      </div>
    </I18nProvider>,
  );
}

function shellParts(html: string): string[] {
  return [...html.matchAll(/data-shell-part="([^"]+)"/g)].map((match) => match[1]);
}

/** A route with its own control fades the shell's toggle in place: the same DOM order and slot. */
it("keeps the toggle mounted between search and downloads when a route owns the control", () => {
  const visible = topBar(false);
  const hidden = topBar(true);
  expect(shellParts(visible)).toEqual(["search", "downloads", "context-toggle"]);
  expect(shellParts(hidden)).toEqual(["search", "downloads", "context-toggle"]);
  expect(visible).not.toContain("data-hidden");
  expect(visible).not.toContain("context-toggle-placeholder");

  const toggle = byRole(hidden, "button", enShell.context.show);
  expect(toggle).not.toBeNull();
  expect(toggle?.attrs["data-shell-part"]).toBe("context-toggle");
  expect(toggle?.attrs["data-hidden"]).toBe("");
  expect(toggle?.attrs["aria-hidden"]).toBe("true");
  expect(toggle?.attrs.tabindex).toBe("-1");
  expect("inert" in (toggle?.attrs ?? {})).toBe(true);
  expect(hidden).not.toContain("context-toggle-placeholder");
});

/** The context toggle states its pressed state where `revealContextColumn` reads it. */
it("states whether the context column is shown", () => {
  const shown = renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <HeaderActivityToggle shown docked={false} onToggle={() => undefined} />
    </I18nProvider>,
  );
  expect(byRole(shown, "button", enShell.context.hide)).not.toBeNull();
  expect(shown).toContain('aria-pressed="true"');
  expect(shown).toContain('data-pressed=""');

  const hidden = renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <HeaderActivityToggle shown={false} docked={false} onToggle={() => undefined} />
    </I18nProvider>,
  );
  expect(byRole(hidden, "button", enShell.context.show)).not.toBeNull();
  expect(hidden).toContain('aria-pressed="false"');
  expect(hidden).not.toContain('data-pressed=""');
});
