// What the "Open this link?" question shows of an address (test round 1, T6): the whole address,
// with its site apart in bold, since the site is what the reader is trusting. A site written with
// letters beyond ASCII is shown again in the ASCII form the platform resolves it by (`xn--...`),
// against look-alike names; an address that puts a user name before the site says so (the site is
// then the part after the "@"). Unless the address hides behind credentials, the question offers
// to trust the site, and the choice is read from `choice` when the reader confirms.

import { useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import type { LinkFacts } from "../../shared/ui/composite/messageMarkup/linkSyntax";
import { HubCheckbox } from "../../shared/ui/primitive/HubCheckbox";

/** The reader's answer to the trust question, filled in as they answer it. */
export interface LinkChoice {
  trust: boolean;
}

export function LinkConfirmDetails({ facts, choice }: { facts: LinkFacts; choice: LinkChoice }) {
  const { messages } = useI18n();
  const text = messages.messageBody.link;
  const [trust, setTrust] = useState(choice.trust);
  return (
    <div data-scope="link-confirm" data-part="root"
      className="hub-has-scope hub-scope-link-confirm hub-has-part hub-part-root"
    >
      <code data-scope="link-confirm" data-part="address" dir="ltr" data-selectable=""
        className="hub-has-scope hub-scope-link-confirm hub-has-part hub-part-address"
      >
        <span data-scope="link-confirm" data-part="address-before"
          className="hub-has-scope hub-scope-link-confirm hub-has-part hub-part-address-before"
        >
          {facts.before}
        </span>
        <strong data-scope="link-confirm" data-part="address-host"
          className="hub-has-scope hub-scope-link-confirm hub-has-part hub-part-address-host"
        >
          {facts.hostShown}
        </strong>
        <span data-scope="link-confirm" data-part="address-after"
          className="hub-has-scope hub-scope-link-confirm hub-has-part hub-part-address-after"
        >
          {facts.after}
        </span>
      </code>
      {facts.nonAscii && (
        <p data-scope="link-confirm" data-part="note" data-tone="warning" data-type="caption"
          className="hub-has-scope hub-scope-link-confirm hub-has-part hub-part-note"
        >
          {text.asciiForm(facts.host)}
        </p>
      )}
      {facts.credentials ? (
        <p data-scope="link-confirm" data-part="note" data-tone="warning" data-type="caption"
          className="hub-has-scope hub-scope-link-confirm hub-has-part hub-part-note"
        >
          {text.credentials}
        </p>
      ) : (
        <HubCheckbox
          checked={trust}
          onCheckedChange={(next) => {
            choice.trust = next;
            setTrust(next);
          }}
          label={text.trustLabel(facts.hostShown)}
          description={text.trustDescription}
        />
      )}
    </div>
  );
}
