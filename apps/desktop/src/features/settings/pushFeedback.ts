import type { PushSettings } from "../../bridge/pushSettingsBridge";

export type PushFeedback = "pending" | "enabled" | "disabled" | "unsupported" | "failed";

/** Only the latest user's change owns feedback; background renewals stay quiet. */
export function createPushFeedback() {
  let sequence = 0, latest: PushSettings | null = null;
  let pending: { id: number; enabled: boolean; revision: number | null } | null = null;
  function observe(value: PushSettings): PushFeedback | null {
    if (latest === null || value.revision >= latest.revision) latest = value;
    if (pending === null || pending.revision === null || latest.revision < pending.revision ||
        latest.explicit !== pending.enabled || latest.state === "pending") return null;
    const result = latest.state === "unsupported" ? "unsupported" : latest.state === "failed" ? "failed" :
      latest.enabled ? "enabled" : "disabled";
    pending = null;
    return result;
  }
  return {
    begin(enabled: boolean) { pending = { id: ++sequence, enabled, revision: null }; return sequence; },
    observe,
    acknowledge(id: number, value: PushSettings): PushFeedback | null {
      if (pending?.id !== id) return null;
      pending.revision = value.revision;
      return observe(value) ?? "pending";
    },
    fail(id: number): PushFeedback | null {
      if (pending?.id !== id) return null;
      pending = null;
      return "failed";
    },
  };
}
