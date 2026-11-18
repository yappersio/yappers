import { Copy, EyeOff } from "lucide-react";
import { useEffect, useState } from "react";

import { loadFriendCode, loadPermanentFriendCode, usePermanentFriendCode } from "../features/people/friendCodeStore";
import { useAddPerson } from "../features/people/useAddPerson";
import { keepShortCodeCaret } from "../features/shortCodes/keepShortCodeCaret";
import { formatShortCodeInput, shareLinkFor } from "../features/shortCodes/shortCode";
import { useI18n } from "../i18n/I18nProvider";
import { HubButton, HubIconButton } from "../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../shared/ui/primitive/HubEmptyState";
import { HubQrFrame } from "../shared/ui/primitive/HubQrFrame";
import { HubTextField } from "../shared/ui/primitive/HubTextField";
import { useMobileFriendCode } from "./MobileFriendCode";
import "./MobileFriends.css";

/**
 * The phone's empty friends list (0.0.1 mobile m10): your own code to share (its QR in the art
 * slot, the code with Copy), then "or" and a field for a friend's code that opens Add person with
 * it filled in, so the first friend is one step away.
 */
export function MobileFriendsEmpty({ accountId }: { accountId: string }) {
  const { messages } = useI18n();
  const text = messages.people;
  const codes = messages.shortCodes;
  const { entry, network, masked, waiting, copyCode } = useMobileFriendCode(accountId);
  const permanent = usePermanentFriendCode(accountId);
  useEffect(() => { void loadPermanentFriendCode(accountId); }, [accountId]);
  const addPerson = useAddPerson(accountId);
  const [code, setCode] = useState("");
  const qr = !masked && permanent?.phase === "ready"
    ? <HubQrFrame value={shareLinkFor(permanent.code)} label={codes.friendCodeQrTitle} size={136} /> : undefined;
  return <HubEmptyState className="mobile-friends-empty" icon={qr} title={text.emptyAcceptedTitle}
    description={text.emptyAcceptedDetail}>
    <div className="mobile-friends-empty-code">
      {masked ? <p className="mobile-friends-empty-note" data-type="caption"><EyeOff aria-hidden="true" size={18} />{messages.shell.identity.friendCodeHidden}</p>
        : waiting ? <p className="mobile-friends-empty-note" data-type="caption" role="status">{network === "connecting" ? codes.connecting : codes.friendCodePreparing}</p>
        : entry?.phase === "failed" ? <><p role="alert" data-type="caption">{text.error(entry.errorCode)}</p>
          <HubButton type="button" variant="secondary" onClick={() => void loadFriendCode(accountId, true)}>{codes.friendCodeRetry}</HubButton></>
        : entry?.phase === "ready" ? <>
          <span className="mobile-friends-empty-value" translate="no">{entry.code}</span>
          <HubIconButton label={codes.copyCode} icon={<Copy size={20} />} onClick={() => void copyCode()} />
        </> : null}
    </div>
    <p className="mobile-friends-empty-or" data-type="section-label">{text.emptyAcceptedOr}</p>
    <form className="mobile-friends-empty-add" onSubmit={event => {
      event.preventDefault();
      if (code.trim() === "") return;
      addPerson(code.trim());
      setCode("");
    }}>
      <HubTextField aria-label={codes.friendFieldLabel} placeholder={codes.friendFieldLabel} value={code}
        onChange={event => { setCode(formatShortCodeInput(event.target.value)); keepShortCodeCaret(event.target); }}
        autoComplete="off" autoCapitalize="characters" spellCheck={false} maxLength={2_749} enterKeyHint="go" />
      <HubButton type="submit" variant="primary" disabled={code.trim() === ""}>{codes.findPerson}</HubButton>
    </form>
  </HubEmptyState>;
}
