import type {
  ActivityItemSnapshot,
  ContentProviderActivitySnapshot,
} from "../../bridge/backend";

export type ActivityChronologyItem =
  | {
      kind: "delivery";
      atMs: number;
      stableId: string;
      item: ActivityItemSnapshot;
    }
  | {
      kind: "provider";
      atMs: number;
      stableId: string;
      item: ContentProviderActivitySnapshot;
    };

export function mergeActivityChronology(
  deliveries: readonly ActivityItemSnapshot[],
  providers: readonly ContentProviderActivitySnapshot[],
  limit: number,
): ActivityChronologyItem[] {
  return [
    ...deliveries.map((item): ActivityChronologyItem => ({
      kind: "delivery",
      atMs: item.createdAtMs,
      stableId: `delivery:${item.deliveryId}:${item.deliveryRevision}`,
      item,
    })),
    ...providers.map((item): ActivityChronologyItem => ({
      kind: "provider",
      atMs: item.occurredAtMs,
      stableId: `provider:${item.sequence}`,
      item,
    })),
  ]
    .sort(
      (left, right) =>
        right.atMs - left.atMs ||
        left.stableId.localeCompare(right.stableId),
    )
    .slice(0, Math.max(0, limit));
}
