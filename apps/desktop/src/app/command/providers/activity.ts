import type { CommandProvider } from "../types";
import { boundedStable } from "./shared";

export const activityProvider: CommandProvider = {
  id: "activity",
  maxResults: 10,
  collect(context, copy) {
    if (context.mode !== "ready") return [];
    const deliveryResults = context.recentActivity.map((item) => ({
      id: `activity:${item.deliveryId}`,
      group: "activity" as const,
      title: item.deliveryId.slice(0, 12),
      subtitle: copy.activitySubtitle(item),
      keywords: [
        item.deliveryId,
        item.packetId,
        item.peerAccountId,
        item.contentType,
        item.state,
      ],
      icon: "activity" as const,
      intent: {
        kind: "open-activity" as const,
        deliveryId: item.deliveryId,
      },
      sourceRevision: context.sourceRevision,
      safeRecentDestination: true,
    }));
    const providerResults = context.providerActivity.map((item) => ({
      id: `activity:provider:${item.sequence}`,
      group: "activity" as const,
      title: copy.providerActivityTitle,
      subtitle: copy.providerActivitySubtitle(item),
      keywords: [
        String(item.sequence),
        item.outcome,
        item.contentIdPrefix ?? "",
        item.ciphertextHashPrefix,
        item.endpointIdPrefix ?? "",
        item.authorizedPeerAccountId ?? "",
      ],
      icon: "activity" as const,
      intent: { kind: "open-activity" as const, deliveryId: null },
      sourceRevision: context.sourceRevision,
      safeRecentDestination: false,
    }));
    return boundedStable([...deliveryResults, ...providerResults], 10);
  },
};
