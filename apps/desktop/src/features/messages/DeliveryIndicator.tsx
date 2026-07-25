import {
  CircleX,
  Clock3,
  Inbox,
  RotateCcw,
} from "lucide-react";
import { AlertIcon, BusyIcon, SuccessIcon } from "../../shared/ui/icons/HubIcons";
import { useEffect, useRef, useState } from "react";

import {
  commandErrorCode,
  retryDelivery,
  type ActivityItemSnapshot,
  type ConversationMessageSnapshot,
  type PacketDeliveryResponse,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { projectMessageDelivery } from "./deliveryProjector";

export function DeliveryIndicator({
  message,
  response,
  activityItems,
  onRetryRequested,
}: {
  message: ConversationMessageSnapshot;
  response: PacketDeliveryResponse | undefined;
  activityItems: readonly ActivityItemSnapshot[];
  onRetryRequested(): void;
}) {
  const { messages } = useI18n();
  const [retryState, setRetryState] = useState<
    { kind: "idle" } | { kind: "pending" } | { kind: "error"; code: string }
  >({ kind: "idle" });
  const generation = useRef(0);
  const projection = projectMessageDelivery(message, response, activityItems);

  useEffect(() => {
    generation.current += 1;
    setRetryState({ kind: "idle" });
    return () => {
      generation.current += 1;
    };
  }, [message.deliveryId, message.peerAccountId]);

  if (projection.kind === "neutral") return null;

  async function retry() {
    if (!projection.retryEligible || retryState.kind === "pending") return;
    generation.current += 1;
    const requestGeneration = generation.current;
    setRetryState({ kind: "pending" });
    try {
      await retryDelivery(message.peerAccountId, message.deliveryId);
      if (generation.current !== requestGeneration) return;
      setRetryState({ kind: "idle" });
      onRetryRequested();
    } catch (error) {
      if (generation.current !== requestGeneration) return;
      setRetryState({ kind: "error", code: commandErrorCode(error) });
    }
  }

  return (
    <div
      className={`message-delivery message-delivery-${projection.kind}`}
      data-delivery-state={projection.kind}
    >
      <span>
        <DeliveryIcon kind={projection.kind} />
        {messages.messages.deliveryState(projection.kind)}
      </span>
      {projection.retryEligible && (
        <button
          type="button"
          onClick={() => void retry()}
          disabled={retryState.kind === "pending"}
        >
          {retryState.kind === "pending" ? (
            <BusyIcon
              className="button-spinner"
              aria-hidden="true"
              size={13}
            />
          ) : (
            <RotateCcw aria-hidden="true" size={13} />
          )}
          {retryState.kind === "pending"
            ? messages.messages.retryPending
            : messages.messages.retryDelivery}
        </button>
      )}
      {retryState.kind === "error" && (
        <span role="alert">
          {messages.messages.retryFailed(retryState.code)}
        </span>
      )}
    </div>
  );
}

function DeliveryIcon({
  kind,
}: {
  kind: Exclude<
    ReturnType<typeof projectMessageDelivery>["kind"],
    "neutral"
  >;
}) {
  switch (kind) {
    case "pending":
      return <Clock3 aria-hidden="true" size={13} />;
    case "queued":
      return <Inbox aria-hidden="true" size={13} />;
    case "verified":
      return <SuccessIcon aria-hidden="true" size={13} />;
    case "failed":
      return <CircleX aria-hidden="true" size={13} />;
    case "degraded":
      return <AlertIcon aria-hidden="true" size={13} />;
  }
}
