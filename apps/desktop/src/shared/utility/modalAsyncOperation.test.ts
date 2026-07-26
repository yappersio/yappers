import { beforeEach, describe, expect, it } from "vitest";

import {
  utilityStore,
  type ModalDescriptor,
} from "../../state/utility/utilityStore";
import { beginModalAsyncOperation } from "./modalAsyncOperation";

const profileModal = {
  kind: "profile-edit" as const,
  target: { accountId: "account-a" },
  origin: "profile-trigger" as const,
} satisfies ModalDescriptor;

function openSession() {
  expect(utilityStore.getState().openModal(profileModal)).toBe(true);
  const modal = utilityStore.getState().modal;
  if (modal.status !== "open") throw new Error("modal did not open");
  return modal.sessionId;
}

describe("modal async operation", () => {
  beforeEach(() => {
    utilityStore.getState().reset();
  });

  it("claims the exact session synchronously and rejects duplicate work", () => {
    const sessionId = openSession();
    const operation = beginModalAsyncOperation(sessionId);

    expect(operation).not.toBeNull();
    expect(utilityStore.getState().modal).toMatchObject({
      status: "open",
      sessionId,
      dismissBlocked: true,
    });
    expect(beginModalAsyncOperation(sessionId)).toBeNull();
  });

  it("keeps failure open and unlocks the same session", () => {
    const sessionId = openSession();
    const operation = beginModalAsyncOperation(sessionId);

    expect(operation?.release()).toEqual({
      status: "updated",
      dismissBlocked: false,
    });
    expect(utilityStore.getState().modal).toMatchObject({
      status: "open",
      sessionId,
      dismissBlocked: false,
    });
  });

  it("closes a successful operation with completed reason", () => {
    const sessionId = openSession();
    const operation = beginModalAsyncOperation(sessionId);

    expect(operation?.complete()).toEqual({
      status: "closed",
      reason: "completed",
    });
    expect(operation?.release()).toEqual({ status: "stale-or-absent" });
    expect(utilityStore.getState().modal).toEqual({ status: "closed" });
  });

  it("uses privileged invalid-target settlement while locked", () => {
    const sessionId = openSession();
    const operation = beginModalAsyncOperation(sessionId);

    expect(operation?.invalidate()).toEqual({
      status: "closed",
      reason: "invalid-target-or-system",
    });
  });

  it("cannot unlock or close a replacement session", () => {
    const firstSessionId = openSession();
    const operation = beginModalAsyncOperation(firstSessionId);
    utilityStore
      .getState()
      .closeModal(firstSessionId, "invalid-target-or-system");
    const replacementSessionId = openSession();

    expect(operation?.complete()).toEqual({ status: "stale-or-absent" });
    expect(operation?.release()).toEqual({ status: "stale-or-absent" });
    expect(utilityStore.getState().modal).toMatchObject({
      status: "open",
      sessionId: replacementSessionId,
      dismissBlocked: false,
    });
  });
});
