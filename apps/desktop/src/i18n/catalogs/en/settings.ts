import type { ContentResourceSettings } from "../../../bridge/backend";

export const settingsMessages = {
  help: "About content sharing",
  title: "Content sharing",
  subtitle: "Local resource policy",
  closeSettings: "Close settings",
  reshare: "Resharing",
  pause: "Pause",
  pauseDetail: "Hold new transfers",
  resources: "Resources",
  diskLimit: "Disk limit",
  contentLimit: "Content limit",
  concurrentTransfers: "Concurrent transfers",
  uploadRate: "Upload rate",
  retention: "Retention",
  conditions: "Conditions",
  network: "Network",
  battery: "Battery",
  diskUsage: "Disk usage",
  content: "Content",
  requireAllowed: "Only when allowed",
  allowUnknown: "Allow when unknown",
  allowConstrained: "Allow when constrained",
  signal: (signal: ContentResourceSettings["networkSignal"]): string => {
    switch (signal) {
      case "allowed":
        return "Allowed";
      case "constrained":
        return "Constrained";
      case "unknown":
        return "Unknown";
    }
  },
  decision: (decision: ContentResourceSettings["decision"]): string => {
    switch (decision) {
      case "allowed":
        return "Enabled";
      case "disabled":
        return "Disabled";
      case "paused":
        return "Paused";
      case "bandwidth_limit":
        return "Bandwidth limit is zero";
      case "network_constrained":
        return "Waiting for network conditions";
      case "battery_constrained":
        return "Waiting for battery conditions";
      case "disk_limit":
        return "Disk limit reached";
      case "content_count_limit":
        return "Content limit reached";
      case "serve_concurrency_limit":
        return "Transfer limit reached";
    }
  },
  error: (code: string): string => {
    if (code === "content_resource_policy_refresh_pending") {
      return "Settings were saved, but current status could not be read.";
    }
    return code === "content_resource_policy_failed"
      ? "Resource policy could not be saved."
      : "Content settings could not be loaded.";
  },
} as const;
