import { useEffect, useRef, useState } from "react";

import {
  getRecentActivity,
  type ActivityItemSnapshot,
  type ConversationMessageSnapshot,
  type PacketDeliveryResponse,
  type RecentActivityResponse,
} from "../../bridge/backend";

export type DeliveryProjectionStatus =
  | "loading"
  | "ready"
  | "refreshing"
  | "degraded";

export interface DeliveryProjectionQuery {
  status: DeliveryProjectionStatus;
  items: ActivityItemSnapshot[];
}

export type MessageDeliveryProjection =
  | { kind: "neutral"; retryEligible: false }
  | { kind: "pending"; retryEligible: boolean }
  | { kind: "queued"; retryEligible: boolean }
  | { kind: "verified"; retryEligible: false }
  | { kind: "failed"; retryEligible: false }
  | { kind: "degraded"; retryEligible: boolean };

export function projectMessageDelivery(
  message: ConversationMessageSnapshot,
  response: PacketDeliveryResponse | undefined,
  activityItems: readonly ActivityItemSnapshot[],
): MessageDeliveryProjection {
  const activity = activityItems.find(
    (item) =>
      item.direction === "outgoing" &&
      item.packetKind === "generic" &&
      item.peerAccountId === message.peerAccountId &&
      (item.deliveryId === message.deliveryId ||
        item.packetId === message.packetId),
  );
  const retryEligible =
    activity?.state === "pending" || activity?.state === "retrying";

  if (
    response?.receiptVerified === true ||
    activity?.state === "sent" ||
    activity?.state === "received"
  ) {
    return { kind: "verified", retryEligible: false };
  }
  if (
    activity?.state === "failed" ||
    activity?.state === "expired" ||
    activity?.state === "unavailable" ||
    activity?.state === "ignored" ||
    activity?.state === "blocked"
  ) {
    return { kind: "failed", retryEligible: false };
  }
  if (
    response !== undefined &&
    (response.deliveryStateDegraded || response.snapshotRefreshFailed)
  ) {
    return { kind: "degraded", retryEligible };
  }
  if (response?.deliveryPath === "mailbox_submitted") {
    return { kind: "queued", retryEligible };
  }
  if (
    response?.outboxPending === true ||
    response?.deliveryPath === "deferred" ||
    retryEligible
  ) {
    return { kind: "pending", retryEligible };
  }
  if (response !== undefined) {
    return { kind: "degraded", retryEligible };
  }
  return { kind: "neutral", retryEligible: false };
}

const inFlight = new Map<string, Promise<RecentActivityResponse>>();

export function useDeliveryProjection(
  accountId: string,
  peerAccountId: string,
  revision: number,
  refreshGeneration: number,
): DeliveryProjectionQuery {
  const [query, setQuery] = useState<DeliveryProjectionQuery>({
    status: "loading",
    items: [],
  });
  const generation = useRef(0);
  const target = `${accountId}:${peerAccountId}`;
  const previousTarget = useRef(target);

  useEffect(() => {
    generation.current += 1;
    const requestGeneration = generation.current;
    let active = true;
    setQuery((current) => {
      const retargeted = previousTarget.current !== target;
      previousTarget.current = target;
      return retargeted
        ? { status: "loading", items: [] }
        : {
            ...current,
            status: current.items.length === 0 ? "loading" : "refreshing",
          };
    });
    const requestKey = `${accountId}:${peerAccountId}:${revision}:${refreshGeneration}`;
    let request = inFlight.get(requestKey);
    if (request === undefined) {
      request = getRecentActivity();
      inFlight.set(requestKey, request);
      void request.then(() => {
        if (inFlight.get(requestKey) === request) inFlight.delete(requestKey);
      }, () => {
        if (inFlight.get(requestKey) === request) inFlight.delete(requestKey);
      });
    }
    void request.then(
      (response) => {
        if (!active || generation.current !== requestGeneration) return;
        setQuery({
          status: "ready",
          items: response.items.filter(
            (item) =>
              item.peerAccountId === peerAccountId &&
              item.direction === "outgoing" &&
              item.packetKind === "generic",
          ),
        });
      },
      () => {
        if (!active || generation.current !== requestGeneration) return;
        setQuery((current) => ({ ...current, status: "degraded" }));
      },
    );
    return () => {
      active = false;
    };
  }, [
    accountId,
    peerAccountId,
    refreshGeneration,
    revision,
    target,
  ]);

  return query;
}
