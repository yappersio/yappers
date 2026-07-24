import { describe, expect, it, vi } from "vitest";

import {
  classifyFeedback,
  feedbackOwnerKey,
  safeDiagnosticCode,
} from "./feedbackModel";
import { createTargetRequestCoordinator } from "./targetRequestCoordinator";

describe("feedback model", () => {
  it("preserves bounded machine codes", () => {
    expect(safeDiagnosticCode("future_safe_code")).toBe("future_safe_code");
    expect(feedbackOwnerKey({
      accountId: "account-a",
      surface: "device",
      targetId: "device-a",
      generation: 3,
    })).toBe("account-a:device:device-a:3");
  });

  it("never exposes prose or oversized backend values", () => {
    expect(safeDiagnosticCode("database failed at C:\\private\\store")).toBe(
      "backend_unavailable",
    );
    expect(safeDiagnosticCode("x".repeat(129))).toBe("backend_unavailable");
    expect(safeDiagnosticCode({ message: "raw Rust error" })).toBe(
      "backend_unavailable",
    );
  });

  it("maps exact codes to bounded placement and outcome", () => {
    expect(classifyFeedback("profile-save", "profile_invalid")).toEqual({
      placement: "field",
      tone: "danger",
      code: "profile_invalid",
    });
    expect(
      classifyFeedback("profile-save", "profile_refresh_pending"),
    ).toEqual({
      placement: "entity",
      tone: "degraded",
      code: "profile_refresh_pending",
    });
    expect(classifyFeedback("route-render", "future_route_code")).toEqual({
      placement: "route",
      tone: "danger",
      code: "future_route_code",
    });
  });
});

describe("target request coordinator", () => {
  it("allows one in-flight request per target generation", async () => {
    const coordinator = createTargetRequestCoordinator();
    const target = { targetId: "account-a", generation: 4 };
    coordinator.activate(target);
    let release: (value: string) => void = () => {};
    const pending = new Promise<string>((resolve) => {
      release = resolve;
    });
    const accept = vi.fn();

    const first = coordinator.run(target, () => pending, accept);
    expect(coordinator.isInFlight(target)).toBe(true);
    expect(await coordinator.run(target, async () => "duplicate", accept)).toBe(
      false,
    );
    release("accepted");
    expect(await first).toBe(true);
    expect(accept).toHaveBeenCalledWith("accepted");
  });

  it("drops a late result after the active target changes", async () => {
    const coordinator = createTargetRequestCoordinator();
    const targetA = { targetId: "account-a", generation: 1 };
    const targetB = { targetId: "account-b", generation: 1 };
    coordinator.activate(targetA);
    let release: (value: string) => void = () => {};
    const pending = new Promise<string>((resolve) => {
      release = resolve;
    });
    const accept = vi.fn();

    const request = coordinator.run(targetA, () => pending, accept);
    coordinator.activate(targetB);
    release("stale-a");
    await request;
    expect(accept).not.toHaveBeenCalled();
  });
});
