import { afterEach, describe, expect, it } from "vitest";

import { giphyAllowed, needsGifPrivacy, useExpressionSession } from "./expressionSessionStore";

afterEach(() => useExpressionSession.getState().reset());

describe("the GIPHY privacy gate", () => {
  it("fails closed for a missing, failed, or private setting", () => {
    expect(giphyAllowed(null)).toBe(false);
    expect(giphyAllowed(undefined)).toBe(false);
    expect(giphyAllowed({ connectionPrivacy: "private", readFailed: false })).toBe(false);
    expect(giphyAllowed({ connectionPrivacy: "standard", readFailed: true })).toBe(false);
    expect(giphyAllowed({ connectionPrivacy: "standard", readFailed: false })).toBe(true);
    expect(needsGifPrivacy(null, false)).toBe(true);
    expect(needsGifPrivacy({ connectionPrivacy: "private" }, false)).toBe(true);
    expect(needsGifPrivacy({ connectionPrivacy: "standard" }, false)).toBe(false);
    expect(needsGifPrivacy({ connectionPrivacy: "private" }, true)).toBe(false);
  });

  it("keeps the confirmation and reveals in the session only", () => {
    useExpressionSession.getState().confirmPicker();
    useExpressionSession.getState().setAutoShowReceived(true);
    useExpressionSession.getState().reveal("message-1");
    expect(useExpressionSession.getState().pickerConfirmed).toBe(true);
    expect(useExpressionSession.getState().revealed.has("message-1")).toBe(true);
    const persisted = JSON.stringify({ ...useExpressionSession.getState() });
    expect(persisted).not.toContain("localStorage");
    useExpressionSession.getState().reset();
    expect(useExpressionSession.getState().pickerConfirmed).toBe(false);
    expect(useExpressionSession.getState().revealed.size).toBe(0);
    expect(useExpressionSession.getState().lastTab).toBe("emoji");
  });
});
