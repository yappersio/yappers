export type FeedbackPlacement =
  | "field"
  | "action"
  | "entity"
  | "route"
  | "account"
  | "shell";

export type FeedbackTone = "danger" | "degraded" | "success";

export interface FeedbackOwner {
  accountId: string;
  surface: "profile" | "device" | "route" | "account" | "shell";
  targetId: string;
  generation: number;
}

export type RetryIntent =
  | {
      kind: "refresh-snapshot";
      target: { accountId: string; generation: number };
    };

export type FeedbackPolicy =
  | {
      durability: "persistent";
      dismissal:
        | "explicit-only"
        | "explicit-or-canonical-resolution";
    }
  | {
      durability: "transient";
      dismissal: "explicit-or-expiry";
    };

export interface FeedbackNotice {
  owner: FeedbackOwner;
  placement: FeedbackPlacement;
  tone: FeedbackTone;
  message:
    | "profile-refresh-pending"
    | "device-refresh-degraded"
    | "device-revoke-committed-degraded"
    | "device-network-refresh-degraded"
    | "open-intent-rejected";
  code: string | null;
  retry: RetryIntent | null;
  policy: FeedbackPolicy;
}

export type FeedbackContext =
  | "profile-save"
  | "device-revoke"
  | "snapshot-startup"
  | "route-render"
  | "account-state";

export interface FeedbackClassification {
  placement: FeedbackPlacement;
  tone: FeedbackTone;
  code: string;
}

const SAFE_CODE = /^[a-z0-9][a-z0-9_.:-]{0,127}$/i;

export type FeedbackSemanticKey = string;

export function safeDiagnosticCode(code: unknown): string {
  return typeof code === "string" && SAFE_CODE.test(code)
    ? code
    : "backend_unavailable";
}

export function feedbackOwnerKey(owner: FeedbackOwner): string {
  return `${owner.accountId}:${owner.surface}:${owner.targetId}:${owner.generation}`;
}

export function feedbackSemanticKey(
  notice: FeedbackNotice,
): FeedbackSemanticKey {
  const outcome =
    notice.message === "open-intent-rejected"
      ? notice.message
      : notice.code ?? notice.message;
  return JSON.stringify([
    notice.owner.accountId,
    notice.owner.surface,
    notice.owner.targetId,
    outcome,
  ]);
}

export function classifyFeedback(
  context: FeedbackContext,
  rawCode: unknown,
): FeedbackClassification {
  const code = safeDiagnosticCode(rawCode);
  if (context === "profile-save" && code === "profile_invalid") {
    return { placement: "field", tone: "danger", code };
  }
  if (
    context === "profile-save" &&
    code === "profile_refresh_pending"
  ) {
    return { placement: "entity", tone: "degraded", code };
  }
  if (
    context === "device-revoke" &&
    code === "device_view_refresh_degraded"
  ) {
    return { placement: "entity", tone: "degraded", code };
  }
  const placement: FeedbackPlacement =
    context === "snapshot-startup"
      ? "shell"
      : context === "route-render"
        ? "route"
        : context === "account-state"
          ? "account"
          : "action";
  return { placement, tone: "danger", code };
}
