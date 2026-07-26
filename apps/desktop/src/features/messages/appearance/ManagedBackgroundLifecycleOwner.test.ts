import { describe, expect, it, vi } from "vitest";

import type { UiLayoutState } from "../../../state/layout/uiLayoutStore";
import { createDefaultUiLayout } from "../../../state/layout/schema";
import { observeSettledManagedBackgroundLayouts } from "./ManagedBackgroundLifecycleOwner";

type ObservedLayoutState = Pick<
  UiLayoutState,
  "accountId" | "document" | "hydration"
>;

describe("managed background layout owner", () => {
  it("observes only ready exact-account document identity transitions", () => {
    const fixture = observableLayout();
    const scheduleCleanup = vi.fn(async () => undefined);
    const unsubscribe = observeSettledManagedBackgroundLayouts(
      fixture.store,
      { scheduleCleanup },
    );
    expect(scheduleCleanup).not.toHaveBeenCalled();

    const accountA = createDefaultUiLayout("account-a");
    fixture.emit({
      accountId: "account-a",
      hydration: "loading",
      document: null,
    });
    fixture.emit({
      accountId: "account-a",
      hydration: "ready",
      document: accountA,
    });
    fixture.emit({
      accountId: "account-a",
      hydration: "ready",
      document: accountA,
    });
    fixture.emit({
      accountId: "account-a",
      hydration: "ready",
      document: { ...accountA, layoutRevision: 1 },
    });
    fixture.emit({
      accountId: "account-b",
      hydration: "loading",
      document: null,
    });
    fixture.emit({
      accountId: "account-b",
      hydration: "ready",
      document: createDefaultUiLayout("account-a"),
    });
    fixture.emit({
      accountId: "account-b",
      hydration: "ready",
      document: createDefaultUiLayout("account-b"),
    });

    expect(scheduleCleanup.mock.calls).toEqual([
      ["account-a"],
      ["account-a"],
      ["account-b"],
    ]);
    unsubscribe();
    fixture.emit({
      accountId: "account-a",
      hydration: "ready",
      document: createDefaultUiLayout("account-a"),
    });
    expect(scheduleCleanup).toHaveBeenCalledTimes(3);
  });
});

function observableLayout() {
  let state: ObservedLayoutState = {
    accountId: null,
    hydration: "idle",
    document: null,
  };
  const listeners = new Set<
    (current: ObservedLayoutState, previous: ObservedLayoutState) => void
  >();
  return {
    store: {
      getState: () => state,
      subscribe(
        listener: (
          current: ObservedLayoutState,
          previous: ObservedLayoutState,
        ) => void,
      ) {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
    },
    emit(next: ObservedLayoutState) {
      const previous = state;
      state = next;
      for (const listener of listeners) listener(state, previous);
    },
  };
}
