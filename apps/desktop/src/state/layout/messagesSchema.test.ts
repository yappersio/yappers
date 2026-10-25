import { describe, expect, it } from "vitest";
import { createDefaultMessagesLayout } from "./messagesSchema";
import { createDefaultUiLayout, parseUiLayoutDocument } from "./schema";

describe("Messages layout after Workspace cutover", () => {
  it("defaults to Classic without retired Canvas fields", () => {
    const messages = createDefaultMessagesLayout();
    expect(messages.lastDestination).toEqual({ type: "classic" });
    expect(messages.classic.lastAccountId).toBeNull();
    expect(messages).not.toHaveProperty("canvases");
    expect(messages).not.toHaveProperty("canvasOrder");
  });
  it("round trips Classic preferences and full appearance", () => {
    const document = createDefaultUiLayout("account-a");
    document.messages.classic.lastAccountId = "peer-a";
    document.messages.classic.appearance.frameTint = "accent";
    expect(parseUiLayoutDocument(document, "account-a")).toEqual(document);
  });
  it("discards retired Canvas data without changing inbox appearance or dock order", () => {
    const document = createDefaultUiLayout("account-a");
    document.dock.order = [{ kind: "space", spaceId: "space-a" }];
    document.messages.classic.lastAccountId = "peer-a";
    document.messages.classic.appearance.frameTint = "accent";
    const retired = { ...document, messages: { ...document.messages,
      lastDestination: { type: "canvas", canvasId: "old" }, canvasOrder: ["old"],
      canvases: { old: { name: "old", source: { kind: "unsupported" } } } } };
    expect(parseUiLayoutDocument(retired, "account-a")).toEqual(document);
    expect(retired.messages).toHaveProperty("canvases");
  });
  it.each([
    { extra: true },
    { classic: { lastAccountId: "../peer", appearance: createDefaultMessagesLayout().classic.appearance } },
    { lastDestination: { type: "unknown" } },
    { lastDestination: { type: "classic", extra: true } },
    { defaults: { appearance: { ...createDefaultMessagesLayout().defaults.appearance, unknown: true } } },
    { classic: { ...createDefaultMessagesLayout().classic, messageBody: "must not persist" } },
  ])("rejects unknown or malformed active preferences %#", (change) => {
    const document = createDefaultUiLayout("account-a");
    expect(parseUiLayoutDocument({ ...document, messages: { ...document.messages, ...change } }, "account-a")).toBeNull();
  });
});
