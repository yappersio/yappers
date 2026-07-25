import type { CommandProvider } from "../types";
import { boundedStable } from "./shared";

export const devicesProvider: CommandProvider = {
  id: "devices",
  maxResults: 12,
  collect(context, copy) {
    if (context.mode !== "ready") return [];
    return boundedStable(
      context.devices.map((device) => ({
        id: `device:${device.deviceId}:${device.deviceGeneration}`,
        group: "devices",
        title: device.deviceId.slice(0, 12),
        subtitle: copy.deviceSubtitle(device),
        keywords: [
          device.deviceId,
          String(device.deviceGeneration),
          device.status,
        ],
        icon: "device",
        intent: {
          kind: "open-device",
          deviceId: device.deviceId,
          deviceGeneration: device.deviceGeneration,
        },
        sourceRevision: context.sourceRevision,
        safeRecentDestination: true,
      })),
      12,
    );
  },
};
