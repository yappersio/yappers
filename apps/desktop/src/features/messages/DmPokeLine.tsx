import { useI18n } from "../../i18n/I18nProvider";
import { useDmPokeLine } from "./pokeInbox";

/**
 * "👋 {name} poked you" above the conversation for a few seconds after a
 * poke. `pokeInbox` owns the one live listener and the five-second expiry, so
 * this line leaves no timer or event listener of its own behind.
 */
export function DmPokeLine({
  peerAccountId,
  peerName,
}: {
  peerAccountId: string;
  peerName: string;
}) {
  const { messages } = useI18n();
  const poke = useDmPokeLine(peerAccountId);
  if (poke === null) return null;
  return (
    <p
      data-scope="messages-conversation"
      data-part="poke-line"
      data-type="caption"
      role="status"
      aria-live="polite"
      className="hub-has-scope hub-scope-messages-conversation hub-has-part hub-part-poke-line"
    >
      {messages.messages.pokes.received(peerName)}
    </p>
  );
}
