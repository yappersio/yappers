import { describe, expect, it } from "vitest";

import type {
  ActivityItemSnapshot,
  ContentProviderActivitySnapshot,
} from "../../bridge/backend";
import { mergeActivityChronology } from "./activityChronology";

describe("activity chronology", () => {
  it("merges delivery and provider records into one bounded newest-first list", () => {
    const delivery = {
      deliveryId: "delivery-a",
      deliveryRevision: 1,
      createdAtMs: 20,
    } as ActivityItemSnapshot;
    const olderDelivery = {
      deliveryId: "delivery-b",
      deliveryRevision: 1,
      createdAtMs: 10,
    } as ActivityItemSnapshot;
    const provider = {
      sequence: 4,
      occurredAtMs: 30,
    } as ContentProviderActivitySnapshot;

    expect(
      mergeActivityChronology([delivery, olderDelivery], [provider], 2).map(
        (entry) => entry.stableId,
      ),
    ).toEqual(["provider:4", "delivery:delivery-a:1"]);
  });

  it("uses stable ids to break equal timestamp ties", () => {
    const first = {
      sequence: 2,
      occurredAtMs: 10,
    } as ContentProviderActivitySnapshot;
    const second = {
      sequence: 1,
      occurredAtMs: 10,
    } as ContentProviderActivitySnapshot;

    expect(
      mergeActivityChronology([], [first, second], 50).map(
        (entry) => entry.stableId,
      ),
    ).toEqual(["provider:1", "provider:2"]);
  });
});
