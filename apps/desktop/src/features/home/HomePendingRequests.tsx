import { useState } from "react";
import { Link } from "react-router";

import { productLocationState } from "../../app/router/routeDescriptors";
import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { AccountIdentityLine } from "../../shared/ui/identity/AccountIdentity";
import { toast } from "../../shared/ui/overlay/toast";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { contactDisplayName, useKnownMemberNames } from "../people/personName";
import { respondToRequest } from "../people/respondToRequest";

/** Requests shown before "All (N)" opens People › Pending. */
const SHOWN_REQUESTS = 3;

/**
 * The latest pending friend requests in "Needs attention" (test 0.0.1 #102), on the unread Spaces'
 * row structure beside them: the person, where they come from, and Accept and Ignore in place.
 */
export function HomePendingRequests({ accountId, requests }: {
  accountId: string;
  requests: readonly ContactSnapshot[];
}) {
  const { messages } = useI18n();
  const text = messages.home;
  const shown = requests.slice(0, SHOWN_REQUESTS);
  return (
    <section data-scope="home-unread" data-part="root" data-kind="requests" aria-labelledby="home-requests-title"
      className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-root"
    >
      <div data-scope="home-unread" data-part="header" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-header">
        <h3 id="home-requests-title" data-scope="home-unread" data-part="title" data-type="section-label"
          className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-title"
        >
          {text.requestsTitle}
        </h3>
        {requests.length > shown.length && (
          <span data-scope="home-unread" data-part="meta" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-meta">
            <Link to="/people/pending" state={productLocationState(accountId)} data-scope="home-unread" data-part="all"
              data-type="caption" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-all"
            >
              {text.requestsAll(requests.length)}
            </Link>
          </span>
        )}
      </div>
      <ul data-scope="home-unread" data-part="list" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-list">
        {shown.map((contact) => (
          <RequestRow key={contact.accountId} accountId={accountId} contact={contact} />
        ))}
      </ul>
    </section>
  );
}

function RequestRow({ accountId, contact }: { accountId: string; contact: ContactSnapshot }) {
  const { messages } = useI18n();
  const people = messages.people;
  const memberNames = useKnownMemberNames();
  const acceptSnapshot = useCanonicalStore((canonical) => canonical.acceptSnapshot);
  const [busy, setBusy] = useState<"accept" | "ignore" | null>(null);
  const name = contactDisplayName(contact, memberNames, messages);

  async function respond(action: "accept" | "ignore") {
    if (busy !== null) return;
    setBusy(action);
    try {
      const code = await respondToRequest(accountId, contact, action, acceptSnapshot, people);
      if (code !== null) toast.show({ tone: "danger", title: people.relationshipError(code) });
    } finally {
      setBusy(null);
    }
  }

  return (
    <li data-scope="home-unread" data-part="item" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-item">
      <div data-scope="home-unread" data-part="row" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-row">
        <span data-scope="home-unread" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-icon">
          <HubAvatar seed={contact.accountId} name={name} size="lg" />
        </span>
        <span data-scope="home-unread" data-part="copy" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-copy">
          <span data-scope="home-unread" data-part="name" data-type="author" data-user-text=""
            className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-name"
          >
            {name}
          </span>
          <span data-scope="home-unread" data-part="channels" data-type="caption"
            className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-channels"
          >
            <AccountIdentityLine accountId={contact.accountId} claimedName={contact.profile?.displayName ?? null} />
          </span>
        </span>
        <span data-scope="home-unread" data-part="count" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-count">
          <HubButton size="sm" variant="primary" state={Boolean(busy === "accept") ? "busy" : "idle"} disabled={busy !== null || !contact.canAccept}
            aria-label={people.acceptPerson(name)} onClick={() => void respond("accept")}
          >
            {people.accept}
          </HubButton>
          <HubButton size="sm" variant="ghost" state={Boolean(busy === "ignore") ? "busy" : "idle"} disabled={busy !== null || !contact.canIgnore}
            onClick={() => void respond("ignore")}
          >
            {people.ignore}
          </HubButton>
        </span>
      </div>
    </li>
  );
}
