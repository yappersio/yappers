import { Copy } from "lucide-react";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { writeClipboardText } from "../../shared/browser/writeClipboardText";
import { HubButton, HubIconButton, type HubButtonState } from "../../shared/ui/primitive/HubButton";
import { AlertIcon, BusyIcon, SuccessIcon } from "../../shared/ui/icons/HubIcons";
import { HubQrFrame } from "../../shared/ui/primitive/HubQrFrame";
import { announceMessage } from "../../shared/ui/primitive/liveAnnouncer";

import { shareLinkFor } from "./shortCode";

const DONE_HOLD_MS = 1200;

/**
 * A copy action's button state: "done" for a moment after the clipboard
 * took the text (announced with `doneLabel`), "failed" when it refused.
 * `copy` takes the text or a promise of it (a long link made on demand).
 */
export function useCopyAction(doneLabel: string): {
  state: HubButtonState;
  copy(text: string | (() => Promise<string | null>)): void;
} {
  const [state, setState] = useState<HubButtonState>("idle");
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(
    () => () => {
      if (timer.current !== null) clearTimeout(timer.current);
    },
    [],
  );
  const copy = useCallback(
    (text: string | (() => Promise<string | null>)) => {
      if (timer.current !== null) clearTimeout(timer.current);
      const settle = (next: HubButtonState) => {
        setState(next);
        if (next === "done") announceMessage(doneLabel);
        timer.current = setTimeout(() => setState("idle"), DONE_HOLD_MS);
      };
      const write = async () => {
        const copied = await writeClipboardText(text);
        if (!copied) {
          setState("idle");
          return;
        }
        settle("done");
      };
      if (typeof text !== "string") setState("busy");
      write().catch(() => settle("failed"));
    },
    [doneLabel],
  );
  return { state, copy };
}

/**
 * A short code as people share it (plan slice FF1): the code itself large in
 * the look's mono face, a caption under it (what it does, when it expires),
 * Copy code and the caller's other actions, and optionally the code's QR
 * beside it, encoding its `yapp.contact` link. Every look styles the
 * `short-code` parts.
 */
export function ShortCodeCard({
  kind,
  code,
  caption,
  qrSize,
  actions,
  utility,
  copyValue,
}: {
  kind: "friend" | "space";
  code: string;
  copyValue?: () => Promise<string | null>;
  caption: ReactNode;
  /** The QR's size beside the code; none for a narrow column, which opens it instead. */
  qrSize?: number;
  actions?: ReactNode;
  /** An optional secondary action beside the code, separate from its sharing actions. */
  utility?: ReactNode;
}) {
  const { messages } = useI18n();
  const text = messages.shortCodes;
  const copyCode = useCopyAction(text.copied);
  const codeValue = (
    <p data-scope="short-code" data-part="code" translate="no"
      className="hub-has-scope hub-scope-short-code hub-has-part hub-part-code"
    >
      {code}
    </p>
  );
  return (
    <div data-scope="short-code" data-part="root" data-kind={kind}
      className="hub-has-scope hub-scope-short-code hub-has-part hub-part-root"
    >
      <div data-scope="short-code" data-part="main"
        className="hub-has-scope hub-scope-short-code hub-has-part hub-part-main"
      >
        {utility === undefined ? codeValue : (
          <div data-scope="short-code" data-part="code-row"
            className="hub-has-scope hub-scope-short-code hub-has-part hub-part-code-row">
            {codeValue}
            {utility}
          </div>
        )}
        <p data-scope="short-code" data-part="caption" data-type="caption"
          className="hub-has-scope hub-scope-short-code hub-has-part hub-part-caption"
        >
          {caption}
        </p>
        <div data-scope="short-code" data-part="actions"
          className="hub-has-scope hub-scope-short-code hub-has-part hub-part-actions"
        >
          {kind === "friend" ? <HubIconButton
            size="sm"
            label={copyCode.state === "done" ? text.copied : text.copyCode}
            aria-label={`${copyCode.state === "done" ? text.copied : text.copyCode} ${code}`}
            aria-busy={copyCode.state === "busy" || undefined}
            disabled={copyCode.state === "busy"}
            data-state={copyCode.state}
            icon={copyCode.state === "busy" ? <BusyIcon aria-hidden="true" size={16} /> : copyCode.state === "failed" ? <AlertIcon aria-hidden="true" size={16} /> : <Copy aria-hidden="true" size={16} />}
            iconAlt={<SuccessIcon aria-hidden="true" size={16} />}
            onClick={() => copyCode.copy(copyValue ?? code)}
          /> : <HubButton
            type="button"
            variant="primary"
            size="sm"
            icon={<Copy aria-hidden="true" size={14} />}
            state={copyCode.state}
            doneLabel={text.copied}
            aria-label={`${text.copyCode} ${code}`}
            onClick={() => copyCode.copy(copyValue ?? code)}
          >
            {text.copyCode}
          </HubButton>}
          {actions}
        </div>
        <p data-scope="short-code" data-part="message" role="status"
          className="hub-has-scope hub-scope-short-code hub-has-part hub-part-message"
        >
          {copyCode.state === "failed" ? text.copyFailed : null}
        </p>
      </div>
      {qrSize !== undefined && <HubQrFrame value={shareLinkFor(code)} label={text.codeQr(code)} size={qrSize} />}
    </div>
  );
}
