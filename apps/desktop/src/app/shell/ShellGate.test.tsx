import { renderToStaticMarkup } from "react-dom/server";
import { StaticRouter } from "react-router";
import { describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";

import { GateFrame } from "./ShellGate";

vi.mock("../bootstrap/SnapshotOwner", () => ({
  useSnapshotCoordinator: () => ({ refresh: () => undefined }),
}));

// The real host draws its dialog into the layer roots, which markup cannot show; a marker stands in.
vi.mock("../../shared/ui/overlay/ConfirmHost", async () => {
  const { createElement } = await import("react");
  return { ConfirmHost: () => createElement("i", { "data-part": "confirm-host" }) };
});

function render(): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <StaticRouter location="/">
        <GateFrame identityRole="import">
          <p>content</p>
        </GateFrame>
      </StaticRouter>
    </I18nProvider>,
  );
}

describe("the frame before the product shell", () => {
  it("hosts the confirmation queue, since the Utility Layer is not mounted yet", () => {
    // Clear words, Back with words typed and Remove photo ask from the onboarding screens.
    const html = render();
    expect(html.match(/data-part="confirm-host"/g)).toHaveLength(1);
    expect(html).toContain("content");
  });
});
