import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { uiSound } from "../../app/sounds/uiSounds";
import { SettingsResult } from "./SettingsPage";

vi.mock("../../app/sounds/uiSounds", () => ({ uiSound: vi.fn() }));
// A component rendered to a string runs no effects. This one runs at once, as it does in the
// window when the confirmation appears.
vi.mock("react", async (importOriginal) => ({
  ...(await importOriginal<typeof import("react")>()),
  useEffect: (effect: () => void) => void effect(),
}));

beforeEach(() => {
  vi.mocked(uiSound).mockClear();
});

describe("the confirmation of a saved setting", () => {
  it("is heard as a saved setting when a success appears", () => {
    const html = renderToStaticMarkup(<SettingsResult tone="success">Network settings saved.</SettingsResult>);
    expect(html).toContain("Network settings saved.");
    expect(vi.mocked(uiSound).mock.calls).toEqual([["successToast"]]);
  });

  it("is silent for a warning and for an error", () => {
    renderToStaticMarkup(<SettingsResult tone="warning">Saved, but not refreshed.</SettingsResult>);
    renderToStaticMarkup(<SettingsResult tone="error">Not saved.</SettingsResult>);
    expect(uiSound).not.toHaveBeenCalled();
  });
});
