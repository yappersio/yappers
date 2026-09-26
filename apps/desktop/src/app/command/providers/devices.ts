import type { CommandProvider } from "../types";
import { stableById } from "./shared";

export const devicesProvider: CommandProvider = {
  id: "devices",
  collect(context, copy) {
    return stableById(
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
    );
  },
};
