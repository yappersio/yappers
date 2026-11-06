import { describe, expect, it } from "vitest";
import { createDefaultMessagesLayout } from "./messagesSchema";
import { createDefaultUiLayout, parseUiLayoutDocument } from "./schema";

describe("Messages layout after Workspace cutover", () => {
  it("defaults to Classic", () => {
    const messages = createDefaultMessagesLayout();
    expect(messages.lastDestination).toEqual({ type: "classic" });
    expect(messages.classic.lastAccountId).toBeNull();
  });
  it("round trips Classic preferences and the Canvas appearance", () => {
    const document = createDefaultUiLayout("account-a");
    document.messages.classic.lastAccountId = "peer-a";
    document.messages.canvas.appearance.incomingBubbleSurface = "soft";
    expect(parseUiLayoutDocument(document, "account-a")).toEqual(document);
  });
  it.each([
    { extra: true },
    { classic: { lastAccountId: "../peer" } },
    { classic: { lastAccountId: null, appearance: createDefaultMessagesLayout().canvas.appearance } },
    { canvas: { appearance: { ...createDefaultMessagesLayout().canvas.appearance, frameTint: "accent" } } },
    { lastDestination: { type: "unknown" } },
    { lastDestination: { type: "canvas", canvasId: "old" } },
    { canvasOrder: ["old"] },
    { lastDestination: { type: "classic", extra: true } },
    { defaults: { appearance: { ...createDefaultMessagesLayout().defaults.appearance, unknown: true } } },
    { classic: { ...createDefaultMessagesLayout().classic, messageBody: "must not persist" } },
  ])("rejects unknown or malformed active preferences %#", (change) => {
    const document = createDefaultUiLayout("account-a");
    expect(parseUiLayoutDocument({ ...document, messages: { ...document.messages, ...change } }, "account-a")).toBeNull();
  });
});
