import { expect, it, vi } from "vitest";
import { deliverApprovedInvite } from "./groupInvites";

it("keeps the approved link only when direct delivery fails", async () => {
  const send = vi.fn(async (_account: string, _text: string) => {});
  send.mockRejectedValueOnce(new Error("unreachable"));
  expect(await deliverApprovedInvite("a", "signed link", send)).toEqual({ account: "a", text: "signed link" });
  expect(await deliverApprovedInvite("b", "another link", send)).toBeNull();
});
