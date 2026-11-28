import { describe, expect, it } from "vitest";
import { createDefaultAppearance } from "./appearanceSchema";
import { createDefaultUiLayout } from "./schema";
import { commitMessagesAppearance, rememberClassicAccount, selectMessagesDestination } from "./messagesMutations";

describe("Messages inbox preference mutations", () => {
  it("remembers valid peer IDs with one revision and ignores unchanged values", () => {
    const initial = createDefaultUiLayout("account-a");
    const remembered = rememberClassicAccount(initial, "peer-a");
    expect(remembered.messages.classic.lastAccountId).toBe("peer-a");
    expect(remembered.layoutRevision).toBe(1);
    expect(initial.messages.classic.lastAccountId).toBeNull();
    expect(rememberClassicAccount(remembered, "peer-a")).toBe(remembered);
    expect(rememberClassicAccount(remembered, "../peer")).toBe(remembered);
    expect(rememberClassicAccount(remembered, "")).toBe(remembered);
    expect(rememberClassicAccount(remembered, null).messages.classic.lastAccountId).toBeNull();
  });
  it("keeps the only inbox destination stable", () => {
    const document = createDefaultUiLayout("account-a");
    expect(selectMessagesDestination(document, { type: "classic" })).toBe(document);
  });
  it("refuses unrevisioned changes at the safe integer boundary", () => {
    const document = createDefaultUiLayout("account-a"); document.layoutRevision = Number.MAX_SAFE_INTEGER;
    expect(rememberClassicAccount(document, "peer-a")).toBe(document);
  });
  it("commits bounded default and per-chat Canvas appearance separately", () => {
    const document = createDefaultUiLayout("account-a");
    const appearance = { ...createDefaultAppearance(), outgoingBubbleSurface: "accent" as const };
    const target = { scope: "chat" as const, accountId: "account-a", chatId: "dm:peer-a" };
    const next = commitMessagesAppearance(document, target, appearance);
    expect(next.messages.canvas.chats["dm:peer-a"]).toEqual(appearance);
    expect(next.messages.defaults).toEqual(document.messages.defaults);
    expect(next.messages.classic).toEqual(document.messages.classic);
    expect(commitMessagesAppearance(next, target, appearance)).toBe(next);
    expect(commitMessagesAppearance(next, target, { ...appearance, bubbleRadius: 10000 })).toBe(next);
    expect(commitMessagesAppearance(next, { ...target, accountId: "other" }, appearance)).toBe(next);
    // Another pane's layer is not touched.
    expect(next.messages.canvas.chats["dm:peer-b"]).toBeUndefined();
    const defaults = commitMessagesAppearance(next, { scope: "defaults", accountId: "account-a" }, appearance);
    expect(defaults.messages.defaults.appearance).toEqual(appearance);
    expect(defaults.layoutRevision).toBe(2);
  });
});
