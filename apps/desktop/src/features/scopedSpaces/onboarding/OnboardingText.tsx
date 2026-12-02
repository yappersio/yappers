// A welcome or a rule as the member reads it: the same markup message text has (bold, links that
// ask before they open), drawn as typed.

import { useMessageBody } from "../../messageBody/useMessageBody";
import { useLocalAccountId } from "../useInviteFlow";

export function OnboardingText({ text }: { text: string }) {
  const accountId = useLocalAccountId();
  const parts = useMessageBody(text, accountId);
  return (
    <div className="space-onboarding-text" data-user-text="" dir="auto">
      {parts.body === undefined ? text : parts.body(null)}
    </div>
  );
}
