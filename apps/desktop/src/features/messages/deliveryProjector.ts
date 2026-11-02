import { useEffect, useRef, useState } from "react";

import {
  getMessageDeliveries,
  type MessageDeliverySnapshot,
  type ConversationMessageSnapshot,
  type PacketDeliveryResponse,
} from "../../bridge/backend";

export type DeliveryProjectionStatus =
  | "loading"
  | "ready"
  | "refreshing"
  | "degraded";

export interface DeliveryProjectionQuery {
  status: DeliveryProjectionStatus;
  items: MessageDeliverySnapshot[];
  /** When the last read failed; kept through a retry until one succeeds. */
  failedAtMs: number | null;
}

export type MessageDeliveryProjection =
  | { kind: "neutral"; retryEligible: false }
  | { kind: "pending"; retryEligible: boolean }
  | { kind: "queued"; retryEligible: boolean }
  | { kind: "sent"; retryEligible: false }
  | { kind: "verified"; retryEligible: false }
  | { kind: "read"; retryEligible: false }
  | { kind: "failed"; retryEligible: false }
  | { kind: "degraded"; retryEligible: boolean };

export function projectMessageDelivery(
  message: ConversationMessageSnapshot,
  response: PacketDeliveryResponse | undefined,
  activityItems: readonly MessageDeliverySnapshot[],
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

  // Only a verified receipt proves delivery: the response's own, or an
  // Activity entry that the peer received the packet. Activity "sent" is not
  // receipt evidence (this device holds no outbox status for the message:
  // another device sent it, or its terminal history was pruned).
  const progress = activity?.localDelivery?.progress;
  if (progress === "read") return { kind: "read", retryEligible: false };
  if (progress === "delivered" || response?.receiptVerified === true || activity?.state === "received") {
    return { kind: "verified", retryEligible: false };
  }
  // Custody is Sent even while another named store is still being retried.
  if (progress === "sent" || response?.deliveryPath === "mailbox_submitted" ||
    activity?.localDelivery?.mailboxStored === true) {
    return { kind: "queued", retryEligible };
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
  if (activity?.state === "sent") {
    return { kind: "sent", retryEligible: false };
  }
  if (
    response !== undefined &&
    (response.deliveryStateDegraded || response.snapshotRefreshFailed)
  ) {
    return { kind: "degraded", retryEligible };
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

const inFlight = new Map<string, Promise<MessageDeliverySnapshot[]>>();
type DeliveryInvalidationListener = (revision: number) => void;
const visibleDeliveryQueries = new Map<
  string,
  Set<DeliveryInvalidationListener>
>();

function deliveryQueryKey(accountId: string, peerAccountId: string) {
  return `${accountId}:${peerAccountId}`;
}

export function subscribeDeliveryProjectionInvalidations(
  accountId: string,
  peerAccountId: string,
  listener: DeliveryInvalidationListener,
): () => void {
  const key = deliveryQueryKey(accountId, peerAccountId);
  const listeners =
    visibleDeliveryQueries.get(key) ?? new Set<DeliveryInvalidationListener>();
  listeners.add(listener);
  visibleDeliveryQueries.set(key, listeners);
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) visibleDeliveryQueries.delete(key);
  };
}

export function invalidateDeliveryProjection(
  accountId: string,
  peerAccountId: string,
  revision: number,
) {
  for (const listener of
    visibleDeliveryQueries.get(deliveryQueryKey(accountId, peerAccountId)) ??
    []) {
    listener(revision);
  }
}

export function invalidateVisibleDeliveryProjections(
  accountId: string,
  revision: number,
) {
  const prefix = `${accountId}:`;
  for (const [key, listeners] of visibleDeliveryQueries) {
    if (!key.startsWith(prefix)) continue;
    for (const listener of listeners) listener(revision);
  }
}

export function useDeliveryProjection(
  accountId: string,
  peerAccountId: string,
  revision: number,
  refreshGeneration: number,
  messages: readonly ConversationMessageSnapshot[],
): DeliveryProjectionQuery {
  const [query, setQuery] = useState<DeliveryProjectionQuery>({
    status: "loading",
    items: [],
    failedAtMs: null,
  });
  const loadedIds = messages
    .filter((message) => message.direction === "outgoing")
    .map((message) => message.deliveryId)
    .sort()
    .join(",");
  const generation = useRef(0);
  const target = `${accountId}:${peerAccountId}`;
  const previousTarget = useRef(target);
  const [eventFloor, setEventFloor] = useState({
    target,
    revision: -1,
  });
  const invalidationRevision =
    eventFloor.target === target ? eventFloor.revision : -1;

  useEffect(
    () =>
      subscribeDeliveryProjectionInvalidations(
        accountId,
        peerAccountId,
        (nextRevision) => {
          setEventFloor((current) =>
            current.target === target &&
            current.revision >= nextRevision
              ? current
              : { target, revision: nextRevision },
          );
        },
      ),
    [accountId, peerAccountId, target],
  );

  useEffect(() => {
    generation.current += 1;
    const requestGeneration = generation.current;
    let active = true;
    setQuery((current) => {
      const retargeted = previousTarget.current !== target;
      previousTarget.current = target;
      return retargeted
        ? { status: "loading", items: [], failedAtMs: null }
        : {
            ...current,
            status: current.items.length === 0 ? "loading" : "refreshing",
          };
    });
    const requestRevision = Math.max(revision, invalidationRevision);
    const requestKey = `${accountId}:${peerAccountId}:${requestRevision}:${refreshGeneration}:${loadedIds}`;
    let request = inFlight.get(requestKey);
    if (request === undefined) {
      request = loadedIds === ""
        ? Promise.resolve([])
        : getMessageDeliveries(peerAccountId, loadedIds.split(","));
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
          failedAtMs: null,
          items: response.filter(
            (item) =>
              item.peerAccountId === peerAccountId &&
              item.direction === "outgoing" &&
              item.packetKind === "generic",
          ),
        });
      },
      () => {
        if (!active || generation.current !== requestGeneration) return;
        setQuery((current) => ({ ...current, status: "degraded", failedAtMs: Date.now() }));
      },
    );
    return () => {
      active = false;
    };
  }, [
    accountId,
    invalidationRevision,
    loadedIds,
    peerAccountId,
    refreshGeneration,
    revision,
    target,
  ]);

  return query;
}
