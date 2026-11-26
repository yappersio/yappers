import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, describedBy } from "../../test/markup";

import { AddSpaceDialog } from "./AddSpaceDialog";

const noop = () => undefined;

function render(): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <AddSpaceDialog open portal={false} onClose={noop} onCreate={noop} onJoin={noop} />
    </I18nProvider>,
  );
}

describe("the Add a Space dialog", () => {
  it("shows the two existing flows as large named cards and a close button", () => {
    const html = render();
    expect(byRole(html, "heading", "Add a Space")).not.toBeNull();
    expect(byRole(html, "button", "New Space")).not.toBeNull();
    expect(byRole(html, "button", "Join a Space")).not.toBeNull();
    expect(byRole(html, "button", "Close")).not.toBeNull();
    expect(describedBy(html, "button", "New Space")).toBe("Set up your own Space");
    expect(describedBy(html, "button", "Join a Space")).toBe("Invite link or code");
  });
});
