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
