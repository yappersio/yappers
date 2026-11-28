import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../../i18n/I18nProvider";
import { createDefaultAppearance } from "../../../state/layout/appearanceSchema";
import { createDefaultUiLayout, type UiLayoutDocument } from "../../../state/layout/schema";

import { CanvasChatSurface } from "./CanvasChatSurface";

const layout = vi.hoisted(() => ({ document: null as UiLayoutDocument | null }));
vi.mock("../../../state/layout/uiLayoutStore", () => ({
  useUiLayoutStore: <Selected,>(selector: (state: {
    document: UiLayoutDocument | null;
    commitAppearance: () => Promise<never>;
  }) => Selected): Selected =>
    selector({ document: layout.document, commitAppearance: async () => { throw new Error("unused"); } }),
}));

function render(chatId: string): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <CanvasChatSurface accountId="account-a" chatId={chatId}>
        <span>{chatId}</span>
      </CanvasChatSurface>
    </I18nProvider>,
  );
}

function background(html: string): string | undefined {
  return /data-appearance-background="([^"]+)"/u.exec(html)?.[1];
}

describe("a Canvas chat's appearance", () => {
  it("renders the background of its own conversation, and none in its neighbour", () => {
    const document = createDefaultUiLayout("account-a");
    document.messages.canvas.chats["dm:peer-a"] = {
      ...createDefaultAppearance(),
      background: { kind: "safe-color", token: "accent" },
    };
    layout.document = document;
    expect(background(render("dm:peer-a"))).toBe("accent");
    expect(background(render("dm:peer-b"))).toBe("none");
  });

  it("keeps a chat's background when focus reorders the panes", () => {
    const document = createDefaultUiLayout("account-a");
    document.messages.canvas.chats["dm:peer-a"] = {
      ...createDefaultAppearance(),
      background: { kind: "safe-color", token: "accent" },
    };
    layout.document = document;
    expect([background(render("dm:peer-b")), background(render("dm:peer-a"))]).toEqual([
      "none",
      "accent",
    ]);
  });
});
