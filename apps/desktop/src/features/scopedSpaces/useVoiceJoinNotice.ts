// A join that was refused says so wherever it was started: the voice stage, the channel list, the
// command palette, Home, a group or a phone. The voice stage itself explains a full call.

import { useEffect } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";

import { SCOPED_VOICE_CALL_FULL_CODES, useScopedVoiceStore } from "./scopedVoiceStore";

export function useVoiceJoinNotice(accountId: string): void {
  const { messages } = useI18n();
  const failed = useScopedVoiceStore((state) =>
    state.accountId === accountId ? state.failedJoin : null,
  );
  useEffect(() => {
    if (failed === null || SCOPED_VOICE_CALL_FULL_CODES.includes(failed.errorCode)) return;
    toast.show({ tone: "danger", title: messages.scopedSpaces.errorMessage(failed.errorCode) });
    // Once per refusal, whatever language is chosen later.
  }, [failed]);
}
