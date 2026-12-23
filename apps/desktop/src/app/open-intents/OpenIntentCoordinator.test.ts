import { describe, expect, it, vi } from "vitest";

import type { ContactSnapshot } from "../../bridge/backend";
import {
  OpenIntentCoordinator,
  type OpenIntentHandlers,
} from "./OpenIntentCoordinator";
import type { AppOpenIntent } from "./types";

const contact = acceptedContact("a".repeat(64));

describe("open-intent coordinator", () => {
  it("retains only Android join previews through onboarding and clears their previous account binding", () => {
    const coordinator = new OpenIntentCoordinator(true);
    const handlers = handlerFixture();
    coordinator.registerHandlers(handlers);
    const first: AppOpenIntent = { kind: "join-space", link: "yapjoin1:first" };
    expect(coordinator.accept(first, 100)).toBe("queued");
    for (const mode of ["uninitialized", "backup-pending", "recovery"] as const) {
      coordinator.setGate({ mode });
      expect(coordinator.pendingCount()).toBe(1);
      expect(handlers.onIntent).not.toHaveBeenCalled();
    }
    expect(coordinator.accept({ kind: "navigate", route: { kind: "devices" } }, 101)).toBe("rejected");
    coordinator.setGate({ mode: "ready", accountId: "owner-a", contacts: [] });
    expect(handlers.onIntent).toHaveBeenCalledTimes(1);
    expect(handlers.onIntent).toHaveBeenLastCalledWith(first);
    coordinator.setGate({ mode: "launching" });
    const bound: AppOpenIntent = { kind: "join-space", link: "yapjoin1:bound" };
    expect(coordinator.accept(bound, 102)).toBe("queued");
    coordinator.setGate({ mode: "ready", accountId: "owner-b", contacts: [] });
    expect(handlers.onIntent).toHaveBeenCalledTimes(1);
    coordinator.setGate({ mode: "uninitialized" });
    const unbound: AppOpenIntent = { kind: "join-space", link: "yapjoin1:unbound" };
    expect(coordinator.accept(unbound, 103)).toBe("queued");
    coordinator.setGate({ mode: "backup-pending" });
    coordinator.setGate({ mode: "recovery" });
    coordinator.setGate({ mode: "ready", accountId: "owner-c", contacts: [] });
    expect(handlers.onIntent).toHaveBeenLastCalledWith(unbound);
    coordinator.setGate({ mode: "launching" });
    coordinator.accept({ kind: "join-space", link: "yapjoin1:reset" }, 104);
    coordinator.reset();
    expect(coordinator.pendingCount()).toBe(0);
  });

  it("joins cold intake and readiness into one ordered dispatcher", () => {
    const coordinator = new OpenIntentCoordinator();
    const handlers = handlerFixture();
    const devices: AppOpenIntent = {
      kind: "navigate",
      route: { kind: "devices" },
    };
    const person: AppOpenIntent = {
      kind: "open-person",
      accountId: contact.accountId,
    };

    expect(coordinator.accept(devices, 100)).toBe("queued");
    expect(coordinator.accept(person, 101)).toBe("queued");
    coordinator.registerHandlers(handlers);
    coordinator.setGate({
      mode: "ready",
      accountId: "owner-a",
      contacts: [contact],
    });

    expect(handlers.onIntent).toHaveBeenNthCalledWith(1, devices);
    expect(handlers.onIntent).toHaveBeenNthCalledWith(2, person);
    expect(coordinator.pendingCount()).toBe(0);
  });

  // Test round 1, T30: while the app lock covers the app the gate is set back to launching, so a
  // link that arrives meanwhile waits and is dispatched after the unlock.
  it("holds a link that arrives while the app is locked, and dispatches it once unlocked", () => {
    const { coordinator, handlers } = readyCoordinator();
    coordinator.setGate({ mode: "launching" });
    const invite: AppOpenIntent = { kind: "join-space", link: "yappers://join/abc" };
    expect(coordinator.accept(invite, 100)).toBe("queued");
    expect(handlers.onIntent).not.toHaveBeenCalled();
    expect(coordinator.pendingCount()).toBe(1);
    coordinator.setGate({ mode: "ready", accountId: "owner-a", contacts: [contact] });
    expect(handlers.onIntent).toHaveBeenCalledExactlyOnceWith(invite);
    expect(coordinator.pendingCount()).toBe(0);
  });

  it("closes what the last link left open when the app locks", () => {
    const { coordinator, handlers } = readyCoordinator();
    coordinator.setGate({ mode: "launching" });
    expect(handlers.onClearEphemeral).toHaveBeenCalled();
  });

  it("deduplicates rapid activation and admits it after the bounded window", () => {
    const coordinator = readyCoordinator();
    const intent: AppOpenIntent = {
      kind: "navigate",
      route: { kind: "activity" },
    };
    expect(coordinator.coordinator.accept(intent, 100)).toBe("dispatched");
    expect(coordinator.coordinator.accept(intent, 101)).toBe("duplicate");
    expect(coordinator.coordinator.accept(intent, 2_101)).toBe("dispatched");
    expect(coordinator.handlers.onIntent).toHaveBeenCalledTimes(2);
  });

  it("rejects unavailable entities without exposing relationship detail", () => {
    const { coordinator, handlers } = readyCoordinator();
    expect(
      coordinator.accept(
        { kind: "open-message", accountId: "b".repeat(64) },
        100,
      ),
    ).toBe("rejected");
    expect(handlers.onIntent).not.toHaveBeenCalled();
    expect(handlers.onRejected).toHaveBeenCalledWith("target-unavailable");
  });

  it("does not bypass onboarding, backup, or recovery", () => {
    for (const mode of [
      "uninitialized",
      "backup-pending",
      "recovery",
    ] as const) {
      const coordinator = new OpenIntentCoordinator();
      const handlers = handlerFixture();
      coordinator.registerHandlers(handlers);
      coordinator.setGate({ mode });
      expect(
        coordinator.accept(
          { kind: "navigate", route: { kind: "devices" } },
          100,
        ),
      ).toBe("rejected");
      expect(handlers.onIntent).not.toHaveBeenCalled();
      expect(handlers.onRejected).toHaveBeenCalledWith("account-not-ready");
    }
  });

  it("keeps an invite or friend link opened before the account exists", () => {
    const links = [
      { kind: "join-space", link: "yappers://spaces/join?link=a" },
      { kind: "add-friend", invite: "invite-a" },
    ] as AppOpenIntent[];
    const coordinator = new OpenIntentCoordinator(false);
    const handlers = handlerFixture();
    coordinator.accept(links[0]!, 100);
    coordinator.setGate({ mode: "uninitialized" });
    coordinator.accept(links[1]!, 200);
    coordinator.setGate({ mode: "backup-pending" });
    coordinator.registerHandlers(handlers);
    expect(handlers.onIntent).not.toHaveBeenCalled();
    coordinator.setGate({ mode: "ready", accountId: "owner-a", contacts: [] });
    for (const link of links) expect(handlers.onIntent).toHaveBeenCalledWith(link);
    expect(handlers.onRejected).not.toHaveBeenCalled();
  });

  it("clears pending and ephemeral state on account change", () => {
    const coordinator = new OpenIntentCoordinator();
    const handlers = handlerFixture();
    coordinator.registerHandlers(handlers);
    coordinator.setGate({
      mode: "ready",
      accountId: "owner-a",
      contacts: [contact],
    });
    coordinator.setGate({ mode: "launching" });
    coordinator.accept({ kind: "navigate", route: { kind: "devices" } }, 100);
    coordinator.setGate({
      mode: "ready",
      accountId: "owner-b",
      contacts: [],
    });
    expect(coordinator.pendingCount()).toBe(0);
    expect(handlers.onClearEphemeral).toHaveBeenCalled();
    expect(handlers.onIntent).not.toHaveBeenCalled();
  });

  it("bounds queued activations and reports overflow", () => {
    const coordinator = new OpenIntentCoordinator();
    const handlers = handlerFixture();
    coordinator.registerHandlers(handlers);
    for (let index = 0; index < 12; index += 1) {
      coordinator.accept(
        { kind: "open-person", accountId: index.toString(16).padStart(64, "0") },
        index,
      );
    }
    expect(coordinator.pendingCount()).toBe(8);
    expect(handlers.onRejected).toHaveBeenCalledWith("queue-overflow");
  });
});

function readyCoordinator() {
  const coordinator = new OpenIntentCoordinator();
  const handlers = handlerFixture();
  coordinator.registerHandlers(handlers);
  coordinator.setGate({
    mode: "ready",
    accountId: "owner-a",
    contacts: [contact],
  });
  return { coordinator, handlers };
}

function handlerFixture(): OpenIntentHandlers {
  return {
    onIntent: vi.fn(),
    onRejected: vi.fn(),
    onClearEphemeral: vi.fn(),
  };
}

function acceptedContact(accountId: string): ContactSnapshot {
  return {
    accountId,
    state: "accepted",
    requestId: null,
    profile: null,
    canAccept: false,
    canIgnore: false,
    canBlock: true,
  };
}
