import type { AppSnapshot } from "../../../bridge/backend";

export const homeMessages = {
  eyebrow: "Your Hub",
  title: "Home",
  introduction: "Identity, governed devices, and known relationships.",
  accountIdentity: "Account identity",
  knownPeople: "Known people",
  accountDevices: "Account devices",
  rootAdminAvailable: "Root admin capability is available on this device",
  standardDeviceAuthority: "Normal device authority",
  deviceGovernance: "Governed account devices",
  deviceIdentity: (id: string, generation: number) =>
    `${id}, generation ${generation}`,
  localRuntime: "Local network runtime",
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
  continue: "Continue",
  openActivity: "Open activity",
  destinations: "Available destinations",
  people: "People",
  peopleSummary: (accepted: string, pending: string) =>
    `${accepted} accepted, ${pending} pending`,
  devices: "Devices",
  deviceSummary: (count: string) =>
    `${count} governed device${count === "1" ? "" : "s"}`,
} as const;
