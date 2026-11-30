// Scoped-protocol bridge: a Space's onboarding (docs/design/space-onboarding.md). Mirrors the
// three `scoped_*` Tauri commands registered from
// `src-tauri/src/scoped_onboarding_commands.rs`: `scoped_space_onboarding` (the local account's
// view of the Space's onboarding), `scoped_set_space_onboarding` (an admin's save) and
// `scoped_accept_space_onboarding` (a member's answer). Both writes answer the shared
// `ScopedOperationResponse`; every refusal is one of the closed `ScopedErrorCode`s:
// `scoped_rejected` for one the Space's rules decide (no `manage_space`, an acceptance of an
// onboarding that changed or was turned off meanwhile) and `scoped_invalid_input` for a draft or
// an answer the backend's own parsers refuse.
//
// Role ids are the lowercase hex ids `scopedSpaceRoles` returns.

import { invoke } from "@tauri-apps/api/core";

import { BridgeValidationError } from "./commandErrors";
import {
  array,
  assertBoolean,
  assertSafeCount,
  assertScopedId,
  exactKeys,
  parseScopedOperationResponse,
  record,
  U32_MAX,
  type ScopedOperationResponse,
} from "./scopedValidation";

export type { ScopedOperationResponse };

/** One answer of a question and the roles choosing it gives. */
export interface ScopedOnboardingOption {
  label: string;
  roleIds: string[];
}

export interface ScopedOnboardingQuestion {
  title: string;
  multiple: boolean;
  required: boolean;
  options: ScopedOnboardingOption[];
}

/** The onboarding a Space holds now. */
export interface ScopedOnboarding {
  operationId: string;
  enabled: boolean;
  requiredVersion: number;
  appliesFromMs: number;
  welcome: string;
  rules: string[];
  questions: ScopedOnboardingQuestion[];
}

/** The local account's view of the Space's onboarding. */
export interface ScopedOnboardingStatus {
  onboarding: ScopedOnboarding | null;
  /** The local member must finish onboarding before taking part. */
  pending: boolean;
  acceptedVersion: number | null;
  /** The local account holds `manage_space`. */
  canManage: boolean;
}

/** What the editor saves. */
export interface ScopedOnboardingDraft {
  enabled: boolean;
  welcome: string;
  rules: string[];
  questions: ScopedOnboardingQuestion[];
  /** Every member, existing ones too, must accept the new version. */
  askEveryoneAgain: boolean;
}

/** The record's bounds: byte limits are UTF-8 bytes of the trimmed text. */
export const SCOPED_ONBOARDING_WELCOME_MAX_BYTES = 1_000;
export const SCOPED_ONBOARDING_MAX_RULES = 10;
export const SCOPED_ONBOARDING_RULE_MAX_BYTES = 300;
export const SCOPED_ONBOARDING_MAX_QUESTIONS = 4;
export const SCOPED_ONBOARDING_TITLE_MAX_BYTES = 120;
export const SCOPED_ONBOARDING_MAX_OPTIONS = 8;
export const SCOPED_ONBOARDING_LABEL_MAX_BYTES = 60;
export const SCOPED_ONBOARDING_MAX_ROLES = 16;

function text(value: unknown, field: string): string {
  if (typeof value !== "string") throw new BridgeValidationError(`${field} is invalid`);
  return value;
}

function parseQuestion(value: unknown): ScopedOnboardingQuestion {
  const question = record(value, "Scoped onboarding question");
  exactKeys(question, ["title", "multiple", "required", "options"], "Scoped onboarding question");
  assertBoolean(question.multiple, "Scoped onboarding question multiple");
  assertBoolean(question.required, "Scoped onboarding question required");
  const options = array(question.options, "Scoped onboarding question options").map((item) => {
    const option = record(item, "Scoped onboarding option");
    exactKeys(option, ["label", "roleIds"], "Scoped onboarding option");
    const roleIds = array(option.roleIds, "Scoped onboarding option roleIds").map((roleId) => {
      assertScopedId(roleId, "roleId");
      return roleId;
    });
    return { label: text(option.label, "Scoped onboarding option label"), roleIds };
  });
  return {
    title: text(question.title, "Scoped onboarding question title"),
    multiple: question.multiple,
    required: question.required,
    options,
  };
}

function parseOnboarding(value: unknown): ScopedOnboarding {
  const onboarding = record(value, "Scoped onboarding");
  exactKeys(
    onboarding,
    ["operationId", "enabled", "requiredVersion", "appliesFromMs", "welcome", "rules", "questions"],
    "Scoped onboarding",
  );
  assertScopedId(onboarding.operationId, "operationId");
  assertBoolean(onboarding.enabled, "Scoped onboarding enabled");
  assertSafeCount(onboarding.requiredVersion, "Scoped onboarding requiredVersion", U32_MAX);
  assertSafeCount(onboarding.appliesFromMs, "Scoped onboarding appliesFromMs");
  return {
    operationId: onboarding.operationId,
    enabled: onboarding.enabled,
    requiredVersion: onboarding.requiredVersion,
    appliesFromMs: onboarding.appliesFromMs,
    welcome: text(onboarding.welcome, "Scoped onboarding welcome"),
    rules: array(onboarding.rules, "Scoped onboarding rules").map((rule) =>
      text(rule, "Scoped onboarding rule"),
    ),
    questions: array(onboarding.questions, "Scoped onboarding questions").map(parseQuestion),
  };
}

export function parseScopedOnboardingStatus(value: unknown): ScopedOnboardingStatus {
  const status = record(value, "Scoped onboarding status");
  exactKeys(
    status,
    ["onboarding", "pending", "acceptedVersion", "canManage"],
    "Scoped onboarding status",
  );
  assertBoolean(status.pending, "Scoped onboarding status pending");
  assertBoolean(status.canManage, "Scoped onboarding status canManage");
  if (status.acceptedVersion !== null) {
    assertSafeCount(status.acceptedVersion, "Scoped onboarding status acceptedVersion", U32_MAX);
  }
  return {
    onboarding: status.onboarding === null ? null : parseOnboarding(status.onboarding),
    pending: status.pending,
    acceptedVersion: status.acceptedVersion,
    canManage: status.canManage,
  };
}

/** The local account's view of the Space's onboarding. */
export async function scopedSpaceOnboarding(spaceId: string): Promise<ScopedOnboardingStatus> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_space_onboarding", { spaceId }).then(parseScopedOnboardingStatus);
}

/** Needs `manage_space`; every role an option names becomes self-assignable. */
export async function scopedSetSpaceOnboarding(
  spaceId: string,
  draft: ScopedOnboardingDraft,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertBoolean(draft.enabled, "enabled");
  assertBoolean(draft.askEveryoneAgain, "askEveryoneAgain");
  for (const question of draft.questions) {
    for (const option of question.options) {
      for (const roleId of option.roleIds) assertScopedId(roleId, "roleId");
    }
  }
  return invoke<unknown>("scoped_set_space_onboarding", { spaceId, draft }).then(
    parseScopedOperationResponse,
  );
}

/**
 * `acceptedVersion` is the shown `requiredVersion`; `answers` holds, for each question in order,
 * the chosen option indices (empty for an unanswered optional question). The Space derives the
 * roles from the options.
 */
export async function scopedAcceptSpaceOnboarding(
  spaceId: string,
  acceptedVersion: number,
  answers: readonly (readonly number[])[],
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertSafeCount(acceptedVersion, "acceptedVersion", U32_MAX);
  for (const answer of answers) {
    for (const index of answer) assertSafeCount(index, "answer index", U32_MAX);
  }
  return invoke<unknown>("scoped_accept_space_onboarding", {
    spaceId,
    acceptedVersion,
    answers,
  }).then(parseScopedOperationResponse);
}
