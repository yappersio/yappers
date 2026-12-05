import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../ui/primitive/HubButton";

import type { CodeStep } from "./codeProgress";
import { NetworkLoader } from "./NetworkLoader";

/**
 * A code being made: the look's `NetworkLoader` with the step in words under it
 * (`useCodeProgress`). Past the slow mark it says so and offers Try again (`onRetry`).
 */
export function CodeLoader({ step, onRetry }: { step: CodeStep; onRetry: () => void }) {
  const { messages } = useI18n();
  const text = messages.shortCodes;
  if (step === "slow") {
    return (
      <>
        <NetworkLoader label={text.codeSlow} />
        <p data-scope="short-code" data-part="message" role="status" data-type="caption"
          className="hub-has-scope hub-scope-short-code hub-has-part hub-part-message"
        >
          {text.codeSlow}
        </p>
        <HubButton type="button" variant="secondary" size="sm" onClick={onRetry}>
          {text.friendCodeRetry}
        </HubButton>
      </>
    );
  }
  const label =
    step === "connecting" ? text.connecting : step === "preparing" ? text.codeStepPreparing : text.codeStepPublishing;
  return <NetworkLoader label={label} caption={label} />;
}
