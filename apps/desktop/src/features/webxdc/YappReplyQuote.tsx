// A reply to a Yapp's own message (what "Bring back to chat" sends, or any reply to a Yapp card)
// quotes it as a compact Yapp card in every reader's chat: the Yapp's icon, its name and Open. The
// name jumps to the original. Open also brings its card into view so it can take the request.

import { useCallback } from "react";

import type { WebxdcAnyInstance } from "../../bridge/webxdcBridge";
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

/** A mounted card may be well outside the viewport. Always jump, even if it takes Open immediately. */
export function openQuotedYapp(instance: string, scrollToOriginal: (() => void) | null): void {
  scrollToOriginal?.();
  if (webxdcStore.getState().runner?.instance.instance === instance) return;
  requestWebxdcOpenFromReminder(instance);
}

/** The inside of the quote's button: the Yapp's mark and name. */
export function YappQuoteBody({ yapp }: { yapp: YappQuote }) {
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
    </>
  );
}

export function useOpenQuotedYapp(yapp: YappQuote | null, scrollToOriginal: (() => void) | null): (() => void) | null {
  const instance = yapp?.instance.instance;
  const open = useCallback(() => {
    if (instance !== undefined) openQuotedYapp(instance, scrollToOriginal);
  }, [instance, scrollToOriginal]);
  return instance === undefined ? null : open;
}
