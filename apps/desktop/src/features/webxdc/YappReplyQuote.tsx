// A reply to a Yapp's own message (what "Bring back to chat" sends, or any reply to a Yapp card)
// quotes it as a compact Yapp card in every reader's chat: the Yapp's icon, its name and Open. The
// card opens the SAME instance through the reminder path (`pendingOpen`, taken by the instance's
// card once it shows) and scrolls to the original only when that card is not on screen. A Yapp this
// device does not hold, or one it cannot run, leaves the ordinary quote.

import { useCallback } from "react";

import type { WebxdcAnyInstance } from "../../bridge/webxdcBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { WebxdcAppIcon, webxdcDisplayName } from "./WebxdcCard";
import {
  instanceForMessage,
  requestWebxdcOpenFromReminder,
  useChannelApp,
  useWebxdcStore,
  webxdcStore,
} from "./webxdcStore";

/** The Yapp a reply quote shows: its instance and name. */
export interface YappQuote {
  instance: WebxdcAnyInstance;
  name: string;
}

/** How long the quote waits for the instance's card to take the open before scrolling to it. */
export const QUOTE_OPEN_SETTLE_MS = 120;

/** Whether this device can run `instance` now (a newer Yappers wrote it, or the platform has no Yapps: it cannot). */
function usable(instance: WebxdcAnyInstance | null | undefined, available: boolean | null): instance is WebxdcAnyInstance {
  return instance !== null && instance !== undefined && available === true && !instance.needsNewer;
}

function quoteOf(instance: WebxdcAnyInstance): YappQuote {
  return { instance, name: webxdcDisplayName(instance) };
}

/** The Yapp a direct-message reply answers, when the host holds an instance for that message. */
export function useDmYappQuote(peerAccountId: string, deliveryId: string, enabled: boolean): YappQuote | null {
  const available = useWebxdcStore((state) => state.available);
  const instance = useWebxdcStore((state) => (enabled ? instanceForMessage(state, peerAccountId, deliveryId) : undefined));
  return usable(instance, available) ? quoteOf(instance) : null;
}

/**
 * The Yapp a Space reply answers: asked of the host only when the quoted message carries files
 * (`maybeApp`); the answer is kept per message like the card's.
 */
export function useChannelYappQuote(
  spaceId: string,
  channelId: string,
  operationId: string,
  maybeApp: boolean,
): YappQuote | null {
  const available = useWebxdcStore((state) => state.available);
  const instance = useChannelApp(spaceId, channelId, operationId, maybeApp);
  return usable(instance, available) ? quoteOf(instance) : null;
}

/**
 * Opens the quoted Yapp: whatever shows that instance takes the open once. When its card is not
 * mounted (far up the chat), `scrollToOriginal` brings it on screen, and the card then takes it.
 */
export function openQuotedYapp(instance: string, scrollToOriginal: (() => void) | null): void {
  if (webxdcStore.getState().runner?.instance.instance === instance) return;
  requestWebxdcOpenFromReminder(instance);
  setTimeout(() => {
    if (webxdcStore.getState().pendingOpen?.instance === instance) scrollToOriginal?.();
  }, QUOTE_OPEN_SETTLE_MS);
}

/** The inside of the quote's button: the Yapp's mark, its name and Open. */
export function YappQuoteBody({ yapp }: { yapp: YappQuote }) {
  const { messages } = useI18n();
  return (
    <>
      <span data-scope="reply-quote" data-part="connector" aria-hidden="true" className="hub-has-scope hub-scope-reply-quote hub-has-part hub-part-connector" />
      <span data-scope="reply-quote" data-part="yapp-icon" className="hub-has-scope hub-scope-reply-quote hub-has-part hub-part-yapp-icon">
        <WebxdcAppIcon size="sm" icon={{ kind: "instance", instance: yapp.instance.instance, iconHash: yapp.instance.iconHash }} />
      </span>
      <span data-scope="reply-quote" data-part="name" data-truncate="" data-user-text="" dir="auto"
        className="hub-has-scope hub-scope-reply-quote hub-has-part hub-part-name">
        {yapp.name}
      </span>
      <span data-scope="reply-quote" data-part="excerpt" data-truncate=""
        className="hub-has-scope hub-scope-reply-quote hub-has-part hub-part-excerpt">
        {messages.webxdc.cardOpen}
      </span>
    </>
  );
}

/** What the quote's click does: open the Yapp, scrolling to its message only if its card is not shown. */
export function useOpenQuotedYapp(yapp: YappQuote | null, scrollToOriginal: (() => void) | null): (() => void) | null {
  const instance = yapp?.instance.instance;
  const open = useCallback(() => {
    if (instance !== undefined) openQuotedYapp(instance, scrollToOriginal);
  }, [instance, scrollToOriginal]);
  return instance === undefined ? null : open;
}
