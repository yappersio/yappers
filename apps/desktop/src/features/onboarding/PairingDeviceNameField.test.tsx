import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { PairingDeviceNameField } from "./PairingDeviceNameField";

describe("the pairing device name field", () => {
  it("is labelled Name this device and prefilled with the default", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <PairingDeviceNameField value="CANER-PC" onChange={() => {}} />
      </I18nProvider>,
    );
    expect(html).toContain("Name this device");
    expect(html).toContain('value="CANER-PC"');
    expect(html).toMatch(/maxlength="64"/i);
  });
});
