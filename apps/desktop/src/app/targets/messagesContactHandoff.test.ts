import { describe, expect, it, vi } from "vitest";

import {
  dispatchCanvasContactIntent,
  executeMessagesContactIntent,
  registerCanvasContactHandoff,
} from "./messagesContactHandoff";

describe("Canvas contact handoff", () => {
  it("dispatches only to the current account-scoped Canvas owner", () => {
    const first = vi.fn(() => true);
    const closeFirst = registerCanvasContactHandoff("account-a", first);
    expect(
      dispatchCanvasContactIntent("account-a", {
        kind: "open-message",
        accountId: "peer-a",
      }),
    ).toBe(true);
    expect(
      dispatchCanvasContactIntent("account-b", {
        kind: "open-message",
        accountId: "peer-a",
      }),
    ).toBe(false);

    const second = vi.fn(() => true);
    const closeSecond = registerCanvasContactHandoff("account-a", second);
    closeFirst();
    expect(
      dispatchCanvasContactIntent("account-a", {
        kind: "open-message",
        accountId: "peer-b",
      }),
    ).toBe(true);
    expect(second).toHaveBeenCalledOnce();
    closeSecond();
    expect(
      dispatchCanvasContactIntent("account-a", {
        kind: "open-message",
        accountId: "peer-b",
      }),
    ).toBe(false);
  });

  it("falls back through the typed Classic route builder", () => {
    const navigate = vi.fn();
    expect(
      executeMessagesContactIntent("account-a", "peer/a", navigate),
    ).toBe("classic");
    expect(navigate).toHaveBeenCalledWith(
      "/messages/classic/peer%2Fa",
      { state: { accountId: "account-a" } },
    );
  });
});
