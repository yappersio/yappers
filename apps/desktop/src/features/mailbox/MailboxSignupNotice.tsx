import { Mailbox } from "lucide-react";

import type { MailboxSignupProgress } from "../../bridge/mailboxSettingsBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubProgress } from "../../shared/ui/primitive/HubProgress";

/**
 * A calm in-progress note while a mailbox signup solves the work its store asked for.
 * It never blocks the screen around it; the solve continues in the background.
 */
export function MailboxSignupNotice({
  status,
  className,
}: {
  status: MailboxSignupProgress;
  className?: string;
}) {
  const { messages } = useI18n();
  const text = messages.mailbox.signup;
  const busy = status.bits > 14;
  return (
    <HubCallout
      tone="info"
      icon={<Mailbox aria-hidden="true" size={18} />}
      className={className}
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
  );
}
