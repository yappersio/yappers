import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";
import { LocalBotsSection, localBotState } from "./LocalBotsSection";

const platform = vi.hoisted(() => ({ mobile: false }));
vi.mock("../../shared/platform/mobileRuntime", async (original) => ({
  ...(await original<typeof import("../../shared/platform/mobileRuntime")>()),
  isMobileRuntime: () => platform.mobile,
}));

function render(mobile: boolean) {
  platform.mobile = mobile;
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <LocalBotsSection hasRooms onJoin={vi.fn()} />
    </I18nProvider>,
  );
}

describe("device bots in Settings", () => {
  it("explains execution rights before creation and uses no web file input", () => {
    const html = render(false);
    expect(html).toContain("Run a bot on this device");
    expect(html).toContain("Only run code you trust.");
    expect(byRole(html, "button", "Create bot")).not.toBeNull();
    expect(byRole(html, "button", "Stop AI everywhere")).not.toBeNull();
    expect(html).not.toContain('type="file"');
  });

  it("mounts no local controls on mobile", () => {
    expect(render(true)).toBe("");
  });

  it("distinguishes no script, stopped, failed to start, supervised and unavailable", () => {
    const status = { account: "a", script: "script" as const, running: false, shouldRun: false };
    expect(localBotState(null)).toBe("unavailable");
    expect(localBotState({ ...status, script: null })).toBe("missing");
    expect(localBotState(status)).toBe("stopped");
    expect(localBotState({ ...status, shouldRun: true })).toBe("failed");
    expect(localBotState({ ...status, shouldRun: true, running: true })).toBe("running");
  });
});
