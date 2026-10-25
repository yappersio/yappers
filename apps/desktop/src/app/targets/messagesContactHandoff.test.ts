import { describe, expect, it, vi } from "vitest";
import { executeMessagesContactIntent } from "./messagesContactHandoff";

describe("ordinary Messages contact handoff", () => {
  it("opens the encoded Classic route without creating an implicit Workspace window", () => {
    const navigate = vi.fn();
    expect(executeMessagesContactIntent("account-a", "peer/a", navigate)).toBe("classic");
    expect(navigate).toHaveBeenCalledWith("/messages/classic/peer%2Fa", { state: { accountId: "account-a" } });
  });
  it("preserves the owner account on each independent navigation", () => {
    const navigate = vi.fn();
    executeMessagesContactIntent("account-a", "peer", navigate);
    executeMessagesContactIntent("account-b", "peer", navigate);
    expect(navigate).toHaveBeenLastCalledWith("/messages/classic/peer", { state: { accountId: "account-b" } });
  });
});
