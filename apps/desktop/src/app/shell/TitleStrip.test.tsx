import { renderToStaticMarkup } from "react-dom/server";
import { expect, it } from "vitest";

import { shellMessages as enShell } from "../../i18n/catalogs/en/shell";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";
import { HeaderActivityToggle } from "./TitleStrip";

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

/** A route with its own control hides the shell's toggle but keeps the slot's box. */
it("leaves an empty slot where a route owns the context control", () => {
  const html = renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <HeaderActivityToggle shown={false} docked={false} onToggle={() => undefined} hidden />
    </I18nProvider>,
  );
  expect(byRole(html, "button", enShell.context.show)).toBeNull();
  expect(byRole(html, "button", enShell.context.hide)).toBeNull();
  expect(html).toContain('data-shell-part="context-toggle-placeholder"');
  expect(html).not.toContain('data-shell-part="context-toggle"');
  expect(html).not.toContain("aria-pressed");
});
