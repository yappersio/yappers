import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";
import { RenameDeviceDialog } from "./RenameDeviceDialog";

function render(): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <RenameDeviceDialog
        currentName="Work phone"
        onSnapshot={() => undefined}
        onClose={() => undefined}
        portal={false}
      />
    </I18nProvider>,
  );
}

describe("the rename device dialog", () => {
  it("prefills the current name and offers save, reset and cancel", () => {
    const html = render();
    expect(html).toContain("Rename this device");
    expect(html).toContain('value="Work phone"');
    expect(html).toMatch(/maxlength="64"/i);
    expect(byRole(html, "button", "Save")).not.toBeNull();
    expect(byRole(html, "button", "Use computer name")).not.toBeNull();
    expect(byRole(html, "button", "Cancel")).not.toBeNull();
  });
});
