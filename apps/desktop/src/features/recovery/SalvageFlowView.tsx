// The recovery screen itself (design: data-recovery-mode.md, section 2): the shared status layout
// with the look's large animation, one step line and the actions, and beneath it the categories the
// scan found. Each row carries its counts and its state; keys are required; a category the keys on
// this device cannot import is disabled with the reason. The view owns no commands, so its states
// are rendered from a DTO in tests.

import { useI18n } from "../../i18n/I18nProvider";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { formatBytes, formatNumber } from "../../i18n/format";
import type { Locale } from "../../i18n/locale";
import type { SalvageCategory, SalvageStatus } from "../../bridge/salvageBridge";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubCheckbox } from "../../shared/ui/primitive/HubCheckbox";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { HubStatusDialog } from "../../shared/ui/overlay/HubStatusDialog";
import {
  canImportCategory,
  categoryBlockedReason,
  doneCategories,
  importSelection,
  salvageTotals,
  visibleCategories,
} from "./salvageModel";

export type SalvagePhase =
  | "loading"
  | "offer"
  | "scanning"
  | "select"
  | "importing"
  | "completed"
  | "failed"
  | "stopped"
  | "unavailable";

/** The screen a status, a pending scan and the first read select. */
export function salvagePhase(
  status: SalvageStatus | null,
  loading: boolean,
  scanning: boolean,
): SalvagePhase {
  if (loading || status === null) return "loading";
  if (scanning) return "scanning";
  switch (status.state) {
    case "available":
      return "offer";
    case "scanned":
      return "select";
    case "importing":
      return "importing";
    case "completed":
      return "completed";
    case "failed":
      return "failed";
    case "skipped":
    case "cancelled":
      return "stopped";
    case "unavailable":
      return "unavailable";
  }
}

/** The one error line a failed command or a failed journal states, never backend prose. */
export function salvageFailure(
  code: string | null,
  locale: Locale,
  fallback: string,
): string {
  if (code === null || !code.startsWith("salvage_")) return fallback;
  return commandErrorMessage(locale, code);
}

/**
 * The codes the old-password field answers, so its message is not repeated above it. An unreadable
 * root or device key is only the field's error while the field is showing; with no field, the
 * host's ordinary failure line says it.
 */
export function isPasswordFailure(
  code: string | null,
  passwordVisible: boolean,
): boolean {
  if (code === "salvage_password_required") return true;
  return (
    passwordVisible &&
    (code === "salvage_root_unreadable" || code === "salvage_device_unreadable")
  );
}

const CATEGORY_COPY_KEYS = {
  keys: "categoryKeys",
  profile: "categoryProfile",
  friends: "categoryFriends",
  blocks: "categoryBlocks",
  spaces: "categorySpaces",
  dm_history: "categoryDmHistory",
  backup_buddies: "categoryBackupBuddies",
  held_copies: "categoryHeldCopies",
  settings: "categorySettings",
  sent_files: "categorySentFiles",
} as const;

function categoryName(
  key: string,
  text: ReturnType<typeof useI18n>["messages"]["salvage"],
): string {
  const copyKey = CATEGORY_COPY_KEYS[key as keyof typeof CATEGORY_COPY_KEYS];
  return copyKey === undefined ? key : text[copyKey];
}

const BLOCKED_REASON_COPY = {
  accountKey: "stateNeedsAccountKey",
  oldDeviceKey: "stateNeedsOldDeviceKey",
  accountRestored: "stateAfterAccountRestored",
} as const;

const OUTCOME_COPY = {
  failed: "stateFailed",
  not_found: "stateNotFound",
  another_version: "stateAnotherVersion",
  unreadable: "stateUnreadable",
} as const;

const NOTE_COPY = {
  account_already_restored: "noteAccountAlreadyRestored",
  database_unreadable: "noteDatabaseUnreadable",
  file_index_unreadable: "noteFileIndexUnreadable",
  file_store_missing: "noteFileStoreMissing",
  reissued_after_device_change: "noteReissuedAfterDeviceChange",
} as const;

/** One row's state line: what it actually did, then the counts the scan found. */
export function categoryState(
  category: SalvageCategory,
  status: SalvageStatus,
  accountReady: boolean,
  text: ReturnType<typeof useI18n>["messages"]["salvage"],
  localeTag: string,
  units: ReturnType<typeof useI18n>["messages"]["common"]["units"],
): string {
  const outcome = category.outcome;
  const parts: string[] = [];
  if (category.key === "keys") parts.push(text.requiredLabel);
  const blocked = categoryBlockedReason(category, status, accountReady);
  // The row is still on offer only until it is done or the job ends; after that its scan counts
  // describe data it did not bring back.
  const onOffer =
    outcome === "skipped" && !category.done && status.state !== "completed";
  if (outcome === "imported") {
    parts.push(text.stateRecovered);
  } else if (outcome === "noted") {
    parts.push(
      category.noteCode === null
        ? text.stateNotImported
        : text[NOTE_COPY[category.noteCode]],
    );
  } else if (outcome === "skipped") {
    // A finished job leaves an unselected category behind; before that the row is still on offer.
    parts.push(
      category.done || status.state === "completed"
        ? text.stateNotImported
        : blocked === null
          ? text.stateAvailable
          : text[BLOCKED_REASON_COPY[blocked]],
    );
  } else {
    parts.push(text[OUTCOME_COPY[outcome]]);
  }
  if (onOffer || outcome === "imported") {
    if (category.read > 0) parts.push(text.stateRead(formatNumber(category.read, localeTag, 0)));
    if (category.damaged > 0) {
      parts.push(text.stateDamaged(formatNumber(category.damaged, localeTag, 0)));
    }
  }
  if (category.skipped > 0) {
    parts.push(text.stateSkipped(formatNumber(category.skipped, localeTag, 0)));
  }
  if (category.bytes > 0) parts.push(formatBytes(category.bytes, localeTag, units));
  return parts.join(" · ");
}

export interface SalvageFlowViewProps {
  status: SalvageStatus | null;
  loading: boolean;
  scanning: boolean;
  busy: boolean;
  /** A command refusal; a failed journal's own code comes from `status.error`. */
  errorCode: string | null;
  selected: ReadonlySet<string>;
  password: string;
  passwordNeeded: boolean;
  /** The current app already has an account, so local-only categories can land. */
  accountReady: boolean;
  onClose(): void;
  onScan(): void;
  onToggle(key: string, checked: boolean): void;
  onPasswordChange(value: string): void;
  onImport(): void;
  onSkip(): void;
  onOpenSettings(): void;
  /** `false`: a static specimen (markup tests), rendered in place, not modal. */
  portal?: boolean;
}

export function SalvageFlowView({
  status,
  loading,
  scanning,
  busy,
  errorCode,
  selected,
  password,
  passwordNeeded,
  accountReady,
  onClose,
  onScan,
  onToggle,
  onPasswordChange,
  onImport,
  onSkip,
  onOpenSettings,
  portal,
}: SalvageFlowViewProps) {
  const { messages, locale, localeTag } = useI18n();
  const text = messages.salvage;
  const phase = salvagePhase(status, loading, scanning);
  const categories = status === null ? [] : visibleCategories(status);
  const failureCode = status?.state === "failed" ? status.error : errorCode;
  const failure = salvageFailure(failureCode, locale, text.failureGeneric);
  const wrongAccount = failureCode === "salvage_wrong_account";
  const totals = salvageTotals(categories);
  const done = doneCategories(categories);
  const canChoose = phase === "select" || phase === "stopped" || phase === "failed";
  const choose = phase === "completed" || phase === "importing" ? false : canChoose;
  const title =
    phase === "offer" || phase === "loading"
      ? text.offerTitle
      : phase === "scanning"
        ? text.scanTitle
        : phase === "select"
          ? text.foundTitle
          : phase === "importing"
            ? text.importingTitle
            : phase === "completed"
              ? text.doneTitle
              : phase === "failed"
                ? text.failedTitle
                : phase === "stopped"
                  ? text.stoppedTitle
                  : text.unavailableTitle;
  const step =
    phase === "loading"
      ? messages.common.loading
      : phase === "offer"
        ? text.offerStep
        : phase === "scanning"
          ? text.scanning
          : phase === "importing"
            ? text.importingStep(formatNumber(done, localeTag, 0))
            : "";
  const result =
    phase === "select"
      ? text.foundResult
      : phase === "completed"
        ? (
            <span data-scope="salvage" data-part="summary">
              {text.summary(
                formatNumber(totals.read, localeTag, 0),
                formatNumber(totals.damaged, localeTag, 0),
                formatNumber(totals.skipped, localeTag, 0),
              )}{" "}
              {text.doneLead}
            </span>
          )
        : phase === "failed"
          ? failure
          : phase === "stopped"
            ? text.stoppedLead
            : phase === "unavailable"
              ? text.unavailableLead
              : null;
  const tip =
    phase === "offer"
      ? { label: messages.common.details, children: text.offerDetail }
      : phase === "scanning"
        ? { label: messages.common.details, children: text.scanningDetail }
        : phase === "importing"
          ? { label: messages.common.details, children: text.importingHint }
          : undefined;
  const showCategories =
    phase === "select" ||
    phase === "importing" ||
    phase === "completed" ||
    (phase === "failed" && !wrongAccount) ||
    phase === "stopped";
  const canImport =
    status !== null &&
    (phase === "select" || phase === "failed" || phase === "stopped") &&
    !wrongAccount &&
    importSelection(status, selected, accountReady).length > 0;
  const showPassword =
    passwordNeeded &&
    status !== null &&
    !wrongAccount &&
    (phase === "select" || phase === "failed" || phase === "stopped");
  const showRootMissing =
    status !== null &&
    !status.rootReadable &&
    !wrongAccount &&
    (phase === "select" || phase === "importing" || phase === "failed" || phase === "stopped");

  const footer =
    phase === "offer" ? (
      <>
        <HubButton type="button" variant="secondary" onClick={onClose}>
          {text.notNow}
        </HubButton>
        <HubButton type="button" variant="primary" onClick={onScan}>
          {text.recover}
        </HubButton>
      </>
    ) : phase === "scanning" ? (
      <HubButton type="button" variant="secondary" onClick={onClose}>
        {messages.common.close}
      </HubButton>
    ) : phase === "select" || phase === "stopped" || (phase === "failed" && !wrongAccount) ? (
      <>
        <HubButton type="button" variant="secondary" disabled={busy} onClick={onClose}>
          {phase === "select" ? text.notNow : messages.common.close}
        </HubButton>
        <HubButton
          type="button"
          variant="primary"
          state={Boolean(busy) ? "busy" : "idle"}
          disabled={!canImport}
          onClick={onImport}
        >
          {phase === "failed" ? text.retryRemaining : text.importSelected}
        </HubButton>
      </>
    ) : phase === "importing" ? (
      <HubButton type="button" variant="secondary" disabled={busy} onClick={onSkip}>
        {text.skip}
      </HubButton>
    ) : phase === "completed" ? (
      <>
        {accountReady ? (
          <HubButton type="button" variant="secondary" onClick={onOpenSettings}>
            {text.openSettings}
          </HubButton>
        ) : null}
        <HubButton type="button" variant="primary" onClick={onClose}>
          {messages.common.close}
        </HubButton>
      </>
    ) : (
      <HubButton type="button" variant="primary" onClick={onClose}>
        {messages.common.close}
      </HubButton>
    );

  return (
    <HubStatusDialog
      open
      portal={portal}
      onClose={onClose}
      title={title}
      closeLabel={messages.common.close}
      size="xl"
      mobilePresentation="page"
      step={step}
      result={result}
      tip={tip}
      busy={busy}
      footer={footer}
      content={
        phase === "loading" ? undefined : (
          <div data-scope="salvage" data-part="content" className="hub-has-scope hub-scope-salvage hub-has-part hub-part-content">
            {showRootMissing && status !== null ? (
              <HubCallout tone="warning" title={text.rootMissingTitle} role="status">
                {text.rootMissingDetail}{" "}
                {accountReady ? text.rootMissingAccount : text.rootMissingLocal}
              </HubCallout>
            ) : null}
            {errorCode !== null &&
            phase !== "failed" &&
            !wrongAccount &&
            !isPasswordFailure(errorCode, showPassword) ? (
              <HubCallout tone="danger" role="alert">{failure}</HubCallout>
            ) : null}
            {showPassword ? (
              <HubField
                label={text.passwordLabel}
                description={text.passwordDescription}
                error={
                  isPasswordFailure(errorCode, showPassword)
                    ? salvageFailure(errorCode, locale, text.failureGeneric)
                    : null
                }
              >
                <HubTextField
                  type="password"
                  value={password}
                  autoComplete="current-password"
                  onChange={(event) => onPasswordChange(event.target.value)}
                />
              </HubField>
            ) : null}
            {showCategories && status !== null ? (
              <ul data-scope="salvage" data-part="categories" className="hub-has-scope hub-scope-salvage hub-has-part hub-part-categories">
                {categories.map((category) => (
                  <li
                    key={category.key}
                    data-scope="salvage"
                    data-part="category"
                    data-outcome={category.outcome}
                    className="hub-has-scope hub-scope-salvage hub-has-part hub-part-category"
                  >
                    <CategoryCheckbox
                      category={category}
                      status={status}
                      accountReady={accountReady}
                      selected={selected}
                      choose={choose}
                      onToggle={onToggle}
                    />
                  </li>
                ))}
              </ul>
            ) : null}
          </div>
        )
      }
    />
  );
}

function CategoryCheckbox({
  category,
  status,
  accountReady,
  selected,
  choose,
  onToggle,
}: {
  category: SalvageCategory;
  status: SalvageStatus;
  accountReady: boolean;
  selected: ReadonlySet<string>;
  choose: boolean;
  onToggle(key: string, checked: boolean): void;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.salvage;
  const required = category.key === "keys";
  const importable = canImportCategory(category, status, accountReady);
  const checked =
    category.done || (required ? importable : importable && selected.has(category.key));
  return (
    <HubCheckbox
      checked={checked}
      disabled={!choose || category.done || !importable || required}
      label={categoryName(category.key, text)}
      description={categoryState(
        category,
        status,
        accountReady,
        text,
        localeTag,
        messages.common.units,
      )}
      onCheckedChange={(next) => onToggle(category.key, next)}
    />
  );
}
