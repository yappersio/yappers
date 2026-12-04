import { RefreshCw } from "lucide-react";
import { useEffect, useState, type ReactNode } from "react";

import {
  rotateSpaceShortCode,
  SPACE_CODE_LIFETIMES,
  type SpaceCodeLifetime,
  type SpaceShortCode,
} from "../../bridge/shortCodesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSelect } from "../../shared/ui/overlay/HubSelect";
import { useConfirm, type ConfirmRequest } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCopyField } from "../../shared/ui/primitive/HubCopyField";
import { HubInfoTip } from "../../shared/ui/primitive/HubInfoTip";
import { spaceShareLinkFor } from "../shortCodes/shortCode";

import { expiryTimerDelay } from "./inviteShare";
import type { MessageCatalog } from "../../i18n/types";

/** One form of the code, under its visible caption. */
function FormRow({ caption, children }: { caption: string; children: ReactNode }) {
  return (
    <div data-scope="space-code-forms" data-part="row"
      className="hub-has-scope hub-scope-space-code-forms hub-has-part hub-part-row"
    >
      <span data-scope="space-code-forms" data-part="caption" data-type="caption" aria-hidden="true"
        className="hub-has-scope hub-scope-space-code-forms hub-has-part hub-part-caption"
      >
        {caption}
      </span>
      {children}
    </div>
  );
}

/** A new short code's lifetime when none was picked: a week. */
export const DEFAULT_SPACE_CODE_LIFETIME: SpaceCodeLifetime = "week";

/** The code a Space code is shared by first: its short code while one lives, else the lookup code. */
export function sharedCodeText(code: SpaceShortCode): string {
  return code.shortCode ?? code.code;
}

/**
 * What picking `next` as the short code's lifetime does (pure): nothing when it is the live code's
 * own; a new code at once when no short code lives (nothing stops working); else a new code once
 * confirmed, as the current one stops working.
 */
export function lifetimeChange(code: SpaceShortCode, next: SpaceCodeLifetime): "none" | "now" | "confirm" {
  if (code.shortCode === null) return "now";
  return next === (code.shortCodeLifetime ?? DEFAULT_SPACE_CODE_LIFETIME) ? "none" : "confirm";
}

/**
 * The confirmation a new short code asks (pure): Rotate code, or a new lifetime. Danger tone, as
 * short codes already shared stop working; `run` makes the code and answers what went wrong, if
 * anything.
 */
export function newShortCodeRequest(
  text: MessageCatalog["inviteFlow"]["share"],
  why: "rotate" | "lifetime",
  run: () => Promise<string | null>,
): ConfirmRequest {
  return {
    title: why === "rotate" ? text.rotateTitle : text.lifetimeTitle,
    description: why === "rotate" ? text.rotateDetail : text.lifetimeDetail,
    confirmLabel: why === "rotate" ? text.rotateConfirm : text.lifetimeConfirm,
    tone: "danger",
    action: async () => {
      const message = await run();
      return message === null ? { ok: true } : { ok: false, message };
    },
  };
}

/**
 * The short code's lifetime picker (item 6): 1 day, 7 days (the default), 30 days or never, with
 * the never warning beside it.
 */
export function SpaceCodeLifetimeSelect({
  value,
  approval,
  disabled = false,
  onChange,
}: {
  value: SpaceCodeLifetime;
  /** Whether joining by the code needs approval; null when it is not known here. */
  approval: boolean | null;
  disabled?: boolean;
  onChange(next: SpaceCodeLifetime): void;
}) {
  const text = useI18n().messages.inviteFlow.share;
  return (
    <div data-scope="space-code-forms" data-part="lifetime"
      className="hub-has-scope hub-scope-space-code-forms hub-has-part hub-part-lifetime"
    >
      <HubSelect
        label={text.lifetimeLabel}
        value={value}
        options={SPACE_CODE_LIFETIMES.map((lifetime) => ({ value: lifetime, label: text.lifetime(lifetime) }))}
        placeholder={text.lifetimeLabel}
        size="sm"
        disabled={disabled}
        onValueChange={(next) => {
          const picked = SPACE_CODE_LIFETIMES.find((lifetime) => lifetime === next);
          if (picked !== undefined) onChange(picked);
        }}
      />
      {value === "never" && <NeverCodeWarning approval={approval} />}
    </div>
  );
}

/**
 * The short inline warning a code that never expires carries, its (?) explaining the risk, and,
 * when the Space lets people in without approval, a hint to turn approval on.
 */
export function NeverCodeWarning({ approval }: { approval: boolean | null }) {
  const text = useI18n().messages.inviteFlow.share;
  return (
    <div data-scope="space-code-forms" data-part="warning" role="note"
      className="hub-has-scope hub-scope-space-code-forms hub-has-part hub-part-warning"
    >
      <p data-scope="space-code-forms" data-part="warning-text" data-type="caption"
        className="hub-has-scope hub-scope-space-code-forms hub-has-part hub-part-warning-text"
      >
        {text.neverWarning}{" "}
        <HubInfoTip label={text.neverTipLabel}>{text.neverTip}</HubInfoTip>
      </p>
      {approval === false && (
        <p data-scope="space-code-forms" data-part="hint" data-type="caption"
          className="hub-has-scope hub-scope-space-code-forms hub-has-part hub-part-hint"
        >
          {text.approvalHint}
        </p>
      )}
    </div>
  );
}

/**
 * Every form a Space code is shared in (item 6), each copyable: the short code `XXXXX-XXXXX` while
 * it lives, the `YAPPERS:` code and the `yapp.contact/space` link (by the short code when there is
 * one); the full link stays with the dialog. Under them the short code's lifetime -- a new one
 * makes a new code, confirmed, as the current one then stops -- and Rotate code (confirmed, danger
 * tone): old short codes stop working, the `YAPPERS:` code and the full link stay. A short code
 * that ended says so and offers a new one of the same lifetime.
 */
export function SpaceCodeForms({
  code,
  approval,
  showLink = true,
  onChanged,
}: {
  code: SpaceShortCode;
  /** Whether joining by the code needs approval; null when it is not known here. */
  approval: boolean | null;
  /** Whether the `yapp.contact/space` link shows here (a surface may show it as its own field). */
  showLink?: boolean;
  onChanged(code: SpaceShortCode): void;
}) {
  const { messages } = useI18n();
  const text = messages.inviteFlow.share;
  const spaces = messages.scopedSpaces;
  const confirm = useConfirm();
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const lifetime = code.shortCodeLifetime ?? DEFAULT_SPACE_CODE_LIFETIME;

  // The short code ends while it is on screen: it no longer shows.
  const endsAt = code.shortCode === null ? null : code.shortCodeExpiresAtMs;
  useEffect(() => {
    if (endsAt === null) return undefined;
    const timer = setTimeout(
      () => onChanged({ ...code, shortCode: null, shortCodeExpiresAtMs: null }),
      expiryTimerDelay(endsAt, Date.now()),
    );
    return () => clearTimeout(timer);
  }, [code, endsAt, onChanged]);

  const rotate = async (next: SpaceCodeLifetime | null): Promise<string | null> => {
    try {
      onChanged(await rotateSpaceShortCode(code.code, next));
      return null;
    } catch (error) {
      return spaces.errorMessage(commandErrorCode(error));
    }
  };
  // Without a live short code nothing stops working: a new one is made at once.
  const rotateNow = (next: SpaceCodeLifetime | null) => {
    setBusy(true);
    setProblem(null);
    void rotate(next).then((message) => {
      setBusy(false);
      setProblem(message);
    });
  };
  const confirmRotate = (why: "rotate" | "lifetime", next: SpaceCodeLifetime | null) =>
    void confirm(newShortCodeRequest(text, why, () => rotate(next)));

  return (
    <div data-scope="space-code-forms" data-part="root"
      className="hub-has-scope hub-scope-space-code-forms hub-has-part hub-part-root"
    >
      {code.shortCode !== null ? (
        <FormRow caption={text.shortCodeLabel}>
          <HubCopyField
            value={code.shortCode}
            label={text.shortCodeLabel}
            copyLabel={messages.ui.copyField.copy}
            copiedLabel={text.copied}
            failedLabel={text.copyFailed}
          />
        </FormRow>
      ) : (
        <div data-scope="space-code-forms" data-part="ended"
          className="hub-has-scope hub-scope-space-code-forms hub-has-part hub-part-ended"
        >
          <p data-scope="space-code-forms" data-part="message" role="status"
            className="hub-has-scope hub-scope-space-code-forms hub-has-part hub-part-message"
          >
            {text.shortEnded}
          </p>
          <HubButton
            type="button"
            variant="secondary"
            size="sm"
            state={busy ? "busy" : "idle"}
            icon={<RefreshCw aria-hidden="true" size={14} />}
            onClick={() => rotateNow(null)}
          >
            {text.newShortCode}
          </HubButton>
        </div>
      )}
      <FormRow caption={text.lookupCodeLabel}>
        <HubCopyField
          value={code.code}
          label={text.lookupCodeLabel}
          copyLabel={messages.ui.copyField.copy}
          copiedLabel={text.copied}
          failedLabel={text.copyFailed}
        />
      </FormRow>
      {showLink && (
        <FormRow caption={text.shareLinkLabel}>
          <HubCopyField
            value={spaceShareLinkFor(sharedCodeText(code))}
            label={text.shareLinkLabel}
            copyLabel={spaces.copyLink}
            copiedLabel={text.copied}
            failedLabel={text.copyFailed}
          />
        </FormRow>
      )}
      <div data-scope="space-code-forms" data-part="controls"
        className="hub-has-scope hub-scope-space-code-forms hub-has-part hub-part-controls"
      >
        <SpaceCodeLifetimeSelect
          value={lifetime}
          approval={approval}
          disabled={busy}
          onChange={(next) => {
            const change = lifetimeChange(code, next);
            if (change === "now") rotateNow(next);
            else if (change === "confirm") confirmRotate("lifetime", next);
          }}
        />
        {code.shortCode !== null && (
          <HubButton
            type="button"
            variant="ghost"
            size="sm"
            icon={<RefreshCw aria-hidden="true" size={14} />}
            onClick={() => confirmRotate("rotate", null)}
          >
            {text.rotate}
          </HubButton>
        )}
      </div>
      <p data-scope="space-code-forms" data-part="message" role={problem === null ? undefined : "alert"}
        className="hub-has-scope hub-scope-space-code-forms hub-has-part hub-part-message"
      >
        {problem}
      </p>
    </div>
  );
}
