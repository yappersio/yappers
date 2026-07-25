import { describe, expect, it, vi } from "vitest";

import { registerCanvasContactHandoff } from "../targets/messagesContactHandoff";
import { executeCommandIntent } from "./executeCommandIntent";

describe("command message handoff", () => {
  it("uses the active Canvas typed handoff before Classic navigation", () => {
    const navigate = vi.fn();
    const handle = vi.fn(() => true);
    const unregister = registerCanvasContactHandoff("account-a", handle);
    executeCommandIntent(
      { kind: "open-message", accountId: "peer-a" },
      "account-a",
      navigate,
      vi.fn(),
      vi.fn(),
    );
    expect(handle).toHaveBeenCalledWith({
      kind: "open-message",
      accountId: "peer-a",
    });
    expect(navigate).not.toHaveBeenCalled();
    unregister();

    executeCommandIntent(
      { kind: "open-message", accountId: "peer-a" },
      "account-a",
      navigate,
      vi.fn(),
      vi.fn(),
    );
    expect(navigate).toHaveBeenCalledWith(
      "/messages/classic/peer-a",
      { state: { accountId: "account-a" } },
    );
  });
});
