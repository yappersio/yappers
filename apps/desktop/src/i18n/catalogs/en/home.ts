import type { AppSnapshot } from "../../../bridge/backend";

export const homeMessages = {
  title: "Home",
  deviceGovernance: "Governed account devices",
  deviceIdentity: (id: string, generation: number) =>
    `${id}, generation ${generation}`,
  networkMeaning:
    "Runtime state does not prove peer availability or delivery completion.",
  networkState: (
    state: AppSnapshot["backend"]["network"]["state"],
  ): string => {
    switch (state) {
      case "ready":
        return "Network runtime is running";
      case "starting":
        return "Network runtime is starting";
      case "waiting_for_account":
        return "Network runtime is waiting for an account";
      case "unconfigured":
        return "Network runtime is not configured";
      case "error":
        return "Network runtime reported an error";
      case "stopped":
        return "Network runtime is stopped";
    }
  },
  attention: "Needs attention",
  pendingRelationships: (count: string) =>
    `${count} pending relationship record${count === "1" ? "" : "s"}`,
  contentStorageDegraded: "Content storage needs maintenance.",
  refreshing: "Refreshing canonical state.",
  refreshFailed: (code: string) =>
    `Canonical state refresh failed. Diagnostic code: ${code}`,
} as const;
