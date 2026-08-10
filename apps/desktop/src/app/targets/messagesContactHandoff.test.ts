import { describe, expect, it, vi } from "vitest";

import {
  cancelCanvasContactDrag,
  dispatchCanvasContactIntent,
  endCanvasContactDrag,
  executeMessagesContactIntent,
  moveCanvasContactDrag,
  registerCanvasContactHandoff,
  startCanvasContactDrag,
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

  it("keeps a registered Canvas as owner while its handler is busy", () => {
    const navigate = vi.fn();
    const handle = vi.fn();
    const close = registerCanvasContactHandoff("account-a", handle);

    expect(
      executeMessagesContactIntent("account-a", "peer-a", navigate),
    ).toBe("canvas");
    expect(handle).toHaveBeenCalledWith({
      kind: "open-message",
      accountId: "peer-a",
    });
    expect(navigate).not.toHaveBeenCalled();
    close();
  });

  it("keeps contact drag dispatch account-scoped and session-owned", () => {
    const drag = {
      start: vi.fn(() => true),
      move: vi.fn(),
      end: vi.fn(),
      cancel: vi.fn(),
    };
    const close = registerCanvasContactHandoff(
      "account-a",
      () => false,
      drag,
    );
    const point = { pointerId: 7, x: 10, y: 20, timestamp: 30 };
    const intent = { kind: "open-message", accountId: "peer-a" } as const;

    expect(startCanvasContactDrag("account-b", intent, point)).toBe(false);
    expect(startCanvasContactDrag("account-a", intent, point)).toBe(true);
    moveCanvasContactDrag("account-b", point);
    moveCanvasContactDrag("account-a", { ...point, pointerId: 8 });
    moveCanvasContactDrag("account-a", point);
    endCanvasContactDrag("account-a", { ...point, pointerId: 8 });
    endCanvasContactDrag("account-a", point);
    cancelCanvasContactDrag("account-a", point);

    expect(drag.start).toHaveBeenCalledOnce();
    expect(drag.move).toHaveBeenCalledOnce();
    expect(drag.end).toHaveBeenCalledOnce();
    expect(drag.cancel).not.toHaveBeenCalled();
    close();
    expect(startCanvasContactDrag("account-a", intent, point)).toBe(false);
  });

  it("cancels one owned drag when owner is replaced or unregistered", () => {
    const drag = {
      start: vi.fn(() => true),
      move: vi.fn(),
      end: vi.fn(),
      cancel: vi.fn(),
    };
    const first = registerCanvasContactHandoff("account-a", () => false, drag);
    const point = { pointerId: 7, x: 10, y: 20, timestamp: 30 };
    const intent = { kind: "open-message", accountId: "peer-a" } as const;
    expect(startCanvasContactDrag("account-a", intent, point)).toBe(true);
    expect(startCanvasContactDrag("account-a", intent, { ...point, pointerId: 8 })).toBe(false);
    const second = registerCanvasContactHandoff("account-a", () => false);
    expect(drag.cancel).toHaveBeenCalledWith(point);
    first();
    second();
  });
});
