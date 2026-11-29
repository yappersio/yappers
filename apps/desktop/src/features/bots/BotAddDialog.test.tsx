import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { botAddPreview, botAddRequest } from "../../bridge/botAddBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";

import { BotAddDialog } from "./BotAddDialog";

vi.mock("../../bridge/botAddBridge", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../bridge/botAddBridge")>()),
  botAddPreview: vi.fn(),
  botAddRequest: vi.fn(),
}));

const noop = () => undefined;

function render(): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <BotAddDialog spaceId={"1".repeat(64)} spaceName="Design" onClose={noop} portal={false} />
    </I18nProvider>,
  );
}

beforeEach(() => {
  vi.mocked(botAddPreview).mockReset();
  vi.mocked(botAddRequest).mockReset();
});

describe("the Add a bot dialog", () => {
  it("opens on the code step: a code field and Look up, no Add yet", () => {
    const html = render();
    expect(byRole(html, "heading", "Add a bot")).not.toBeNull();
    expect(html).toContain("You will see who it is before anything is sent.");
    expect(byRole(html, "button", "Look up")).not.toBeNull();
    expect(byRole(html, "button", "Add bot")).toBeNull();
  });

  it("sends nothing to the bot by being shown", () => {
    render();
    expect(botAddPreview).not.toHaveBeenCalled();
    expect(botAddRequest).not.toHaveBeenCalled();
  });
});
