import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { parseMarkup, textContent } from "../../test/markup";

import { CameraDeviceSelectView } from "./CameraDeviceSelect";
import type { VideoInputsSnapshot } from "./videoDevices";

const LISTED: VideoInputsSnapshot = {
  present: true,
  inputs: [
    { deviceId: "webcam", label: "Integrated Webcam" },
    { deviceId: "obs", label: "OBS Virtual Camera" },
  ],
};

function render(devices: VideoInputsSnapshot, chosen: string | null, locale: "en" | "tr" = "en") {
  return textContent(
    parseMarkup(
      renderToStaticMarkup(
        <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
          <CameraDeviceSelectView devices={devices} chosen={chosen} onChange={() => {}} onOpen={() => {}} />
        </I18nProvider>,
      ),
    ),
  );
}

describe("CameraDeviceSelectView", () => {
  it("shows the chosen camera, or System default", () => {
    expect(render(LISTED, "obs")).toContain("OBS Virtual Camera");
    expect(render(LISTED, null)).toContain("System default");
    expect(render(LISTED, null, "tr")).toContain("Kamera");
  });

  it("keeps a camera that is gone shown as unavailable, never switched silently", () => {
    expect(render(LISTED, "unplugged")).toContain("Unavailable device");
  });

  it("calls nothing unavailable while the webview still hides the names", () => {
    expect(render({ present: true, inputs: [] }, "obs")).not.toContain("Unavailable device");
  });
});
