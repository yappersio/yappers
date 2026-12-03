import { Mailbox } from "lucide-react";

import type { MailboxSignupProgress } from "../../bridge/mailboxSettingsBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubProgress } from "../../shared/ui/primitive/HubProgress";

/**
 * A calm in-progress note while a mailbox signup solves the work its store asked for.
 * It never blocks the screen around it; the solve continues in the background. The
 * closed slot keeps its measured height transition so the card around it morphs.
 */
export function MailboxSignupNotice({
  status,
  className,
}: {
  status: MailboxSignupProgress | null;
  className?: string;
}) {
  const { messages } = useI18n();
  const text = messages.mailbox.signup;
  const busy = status !== null && status.bits > 14;
  return (
    <div
      data-scope="mailbox-signup"
      data-part="slot"
      data-state={status === null ? "closed" : "open"}
      aria-hidden={status === null ? "true" : undefined}
      className={["hub-scope-mailbox-signup-slot", className].filter(Boolean).join(" ")}
    >
      {status !== null && (
        <div data-scope="mailbox-signup" data-part="content"
          className="hub-scope-mailbox-signup-content"
        >
          <HubCallout
            tone="info"
            icon={<Mailbox aria-hidden="true" size={18} />}
            role="status"
            data-scope="mailbox-signup"
            data-part="notice"
            data-busy={busy ? "" : undefined}
          >
            <p data-scope="mailbox-signup" data-part="message" data-type="body">
              {text.progress}
              {busy ? ` ${text.busy}` : ""}
            </p>
            <HubProgress label={text.label} />
          </HubCallout>
        </div>
      )}
    </div>
  );
}
