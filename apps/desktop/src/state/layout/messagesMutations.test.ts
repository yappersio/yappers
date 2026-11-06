import { describe, expect, it } from "vitest";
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
  it("commits bounded default and Canvas appearance separately", () => {
    const document = createDefaultUiLayout("account-a");
    const appearance = { ...document.messages.canvas.appearance, outgoingBubbleSurface: "accent" as const };
    const next = commitMessagesAppearance(document, { scope: "canvas", accountId: "account-a" }, appearance);
    expect(next.messages.canvas.appearance).toEqual(appearance);
    expect(next.messages.defaults).toEqual(document.messages.defaults);
    expect(next.messages.classic).toEqual(document.messages.classic);
    expect(commitMessagesAppearance(next, { scope: "canvas", accountId: "account-a" }, appearance)).toBe(next);
    expect(commitMessagesAppearance(next, { scope: "canvas", accountId: "account-a" }, { ...appearance, bubbleRadius: 10000 })).toBe(next);
    expect(commitMessagesAppearance(next, { scope: "canvas", accountId: "other" }, appearance)).toBe(next);
    const defaults = commitMessagesAppearance(next, { scope: "defaults", accountId: "account-a" }, appearance);
    expect(defaults.messages.defaults.appearance).toEqual(appearance);
    expect(defaults.layoutRevision).toBe(2);
  });
});
