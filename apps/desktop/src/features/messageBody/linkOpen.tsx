// Opening a link from a message (test round 1, T6): nothing leaves the app without the reader's
// word. A link to a site the reader has not trusted asks first, in the shared confirmation
// ("Open this link?", with the site apart and "Trust <site>"), and only then goes to the default
// browser through the opener plugin, which the bridge limits to http and https
// (`linkOpenerBridge.ts`). A link to a trusted site opens at once, unless the address carries
// credentials (the site the reader trusted is then not the whole story). This is the one road
// every link takes: the message body, the embeds' "Open in browser", and the shared-content
// panel's Links tab.
//
// Two presses on the same link while its question is open ask it once: the second press gets the
// first's answer. A press on a link that is not a web address is refused without a word (the
// parser never makes one). Trust is read when the link is pressed, so a site trusted or taken
// back a moment ago counts at once.

import { useMemo } from "react";

import { isOpenableUrl, openExternalUrl } from "../../bridge/linkOpenerBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import { commandErrorMessage } from "../../i18n/commandErrors";
import type { Locale } from "../../i18n/locale";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { linkFacts, type LinkFacts } from "../../shared/ui/composite/messageMarkup/linkSyntax";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm, type Confirm, type ConfirmRequest } from "../../shared/ui/overlay/useConfirm";

import { LinkConfirmDetails, type LinkChoice } from "./LinkConfirmDetails";
import { isTrustedHost, linkPolicyStore } from "./linkPolicyStore";

type LinkText = MessageCatalog["messageBody"]["link"];

/** How a press on a link ended. */
export type LinkOpenOutcome =
  /** The browser was asked to open it. */
  | "opened"
  /** The reader turned the question down (or it was left unanswered). */
  | "declined"
  /** Not a web address: nothing happened. */
  | "refused"
  /** A trusted site's link could not be opened. */
  | "failed";

export interface LinkOpenDependencies {
  accountId: string;
  locale?: Locale;
  isTrusted(host: string): boolean;
  trust(host: string): void;
  open(href: string): Promise<void>;
  confirm: Confirm;
  text: LinkText;
  /** A link that opened without a question could not be opened. */
  failed(message: string): void;
}

/**
 * The question `facts` asks: the address, the choice to trust the site, and the opening itself,
 * which runs while the dialog stays open (a failure shows in the dialog, where the reader can try
 * again or cancel).
 */
export function linkConfirmRequest(
  facts: LinkFacts,
  choice: LinkChoice,
  dependencies: Pick<LinkOpenDependencies, "trust" | "open" | "text" | "locale">,
): ConfirmRequest {
  const { text } = dependencies;
  return {
    title: text.confirmTitle,
    description: text.confirmDescription,
    details: <LinkConfirmDetails facts={facts} choice={choice} />,
    confirmLabel: text.confirmLabel,
    action: async () => {
      try {
        await dependencies.open(facts.href);
      } catch (error) {
        return { ok: false, message: commandErrorMessage(dependencies.locale ?? "en", commandErrorCode(error)) };
      }
      if (choice.trust) dependencies.trust(facts.host);
      return { ok: true };
    },
  };
}

async function decide(
  dependencies: LinkOpenDependencies,
  facts: LinkFacts,
): Promise<LinkOpenOutcome> {
  if (!facts.credentials && dependencies.isTrusted(facts.host)) {
    try {
      await dependencies.open(facts.href);
      return "opened";
    } catch (error) {
      dependencies.failed(commandErrorMessage(dependencies.locale ?? "en", commandErrorCode(error)));
      return "failed";
    }
  }
  const answer = await dependencies.confirm(
    linkConfirmRequest(facts, { trust: false }, dependencies),
  );
  return answer.status === "confirmed" ? "opened" : "declined";
}

/** The questions being asked, by account and address: a repeated press joins the open one. */
const asking = new Map<string, Promise<LinkOpenOutcome>>();

/**
 * The function that opens links for `dependencies.accountId`. `written` is the address as the
 * message wrote it (the question shows it, and its site as written); `href` is what opens.
 */
export function createLinkOpener(
  dependencies: LinkOpenDependencies,
): (href: string, written?: string) => Promise<LinkOpenOutcome> {
  return (href, written = href) => {
    if (!isOpenableUrl(href)) return Promise.resolve("refused");
    const facts = linkFacts(written, href);
    if (facts === null) return Promise.resolve("refused");
    const key = `${dependencies.accountId}\n${facts.href}`;
    const running = asking.get(key);
    if (running !== undefined) return running;
    const outcome = decide(dependencies, facts).finally(() => asking.delete(key));
    asking.set(key, outcome);
    return outcome;
  };
}

/** The opener for `accountId`, over the shared confirmation, this device's trust and the browser. */
export function useLinkOpener(
  accountId: string,
): (href: string, written?: string) => Promise<LinkOpenOutcome> {
  const confirm = useConfirm();
  const { messages, locale } = useI18n();
  const text = messages.messageBody.link;
  return useMemo(
    () =>
      createLinkOpener({
        accountId,
        locale,
        isTrusted: (host) => isTrustedHost(linkPolicyStore.getState().policy, accountId, host),
        trust: (host) => linkPolicyStore.getState().trustHost(accountId, host),
        open: openExternalUrl,
        confirm,
        text,
        failed: (title) => toast.show({ tone: "danger", title }),
      }),
    [accountId, confirm, text, locale],
  );
}
