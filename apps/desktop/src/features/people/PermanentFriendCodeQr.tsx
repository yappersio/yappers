import { RefreshCw } from "lucide-react";
import { useEffect, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { NetworkLoader } from "../../shared/network/NetworkLoader";
import type { ConfirmRequest } from "../../shared/ui/overlay/confirmQueue";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCopyField } from "../../shared/ui/primitive/HubCopyField";
import { HubDisclosure } from "../../shared/ui/primitive/HubDisclosure";
import { HubQrFrame } from "../../shared/ui/primitive/HubQrFrame";
import { useAppLockPhase } from "../lock/appLockStore";
import { shareLinkFor } from "../shortCodes/shortCode";

import {
  loadPermanentFriendCode,
  rotatePermanentCode,
  usePermanentFriendCode,
} from "./friendCodeStore";

const QR_SIZE = 240;

/**
 * Change link's confirmation (pure): the old link and QR stop working, so
 * anyone who has them needs the new ones; `run` changes the permanent code
 * and returns the refusal's error code, if any, shown in People's words.
 */
export function changeFriendLinkRequest(
  text: MessageCatalog["shortCodes"],
  errorText: (code: string) => string,
  run: () => Promise<string | null>,
): ConfirmRequest {
  return {
    title: text.changeLinkTitle,
    description: text.changeLinkDetail,
    confirmLabel: text.changeLink,
    action: async () => {
      const errorCode = await run();
      return errorCode === null ? { ok: true } : { ok: false, message: errorText(errorCode) };
    },
  };
}

/**
 * The friend QR (R-FRIEND-1): the permanent friend code as its
 * `yapp.contact` link, as a QR and a link to copy, with Change link behind its
 * confirmation. It is read when first shown; a failure says why, with Try
 * again. The short code stays on the card that opens this. Given `fullInvite`,
 * the long friend invite waits behind a collapsed Full link: the fallback when
 * the code cannot be looked up.
 */
export function PermanentFriendCodeQr({
  accountId,
  fullInvite = null,
}: {
  accountId: string;
  fullInvite?: string | null;
}) {
  const { messages } = useI18n();
  const text = messages.shortCodes;
  const confirm = useConfirm();
  const entry = usePermanentFriendCode(accountId);
  const [fullOpen, setFullOpen] = useState(false);
  // A locked app asks for no code (`friendCodeStore.ts`); the unlock reads it again.
  const locked = useAppLockPhase() === "locked";
  useEffect(() => {
    if (!locked) void loadPermanentFriendCode(accountId);
  }, [accountId, locked]);

  if (entry === null || entry.phase === "loading") {
    return <NetworkLoader label={text.friendCodePreparing} />;
  }
  if (entry.phase === "failed") {
    return (
      <div data-scope="short-code" data-part="empty"
        className="hub-has-scope hub-scope-short-code hub-has-part hub-part-empty"
      >
        <p data-scope="short-code" data-part="message" role="alert"
          className="hub-has-scope hub-scope-short-code hub-has-part hub-part-message"
        >
          {messages.people.error(entry.errorCode)}
        </p>
        <HubButton
          type="button"
          variant="secondary"
          size="sm"
          icon={<RefreshCw aria-hidden="true" size={14} />}
          onClick={() => void loadPermanentFriendCode(accountId, true)}
        >
          {text.friendCodeRetry}
        </HubButton>
      </div>
    );
  }
  const code = entry.code;
  const link = shareLinkFor(code);
  return (
    <div data-scope="short-code" data-part="qr-dialog"
      className="hub-has-scope hub-scope-short-code hub-has-part hub-part-qr-dialog"
    >
      <HubQrFrame value={link} label={text.friendCodeQrTitle} size={QR_SIZE} />
      <HubCopyField
        value={link}
        label={text.friendLinkLabel}
        copyLabel={text.copyLink}
        copiedLabel={messages.ui.copyField.copied}
        failedLabel={messages.ui.copyField.failed}
        format="code"
      />
      <p data-scope="short-code" data-part="caption" data-type="caption"
        className="hub-has-scope hub-scope-short-code hub-has-part hub-part-caption"
      >
        {text.friendCodeQrDetail}
      </p>
      {fullInvite !== null && (
        <FullLinkDisclosure
          open={fullOpen}
          onOpenChange={setFullOpen}
          value={fullInvite}
          label={messages.people.friendInvite}
        />
      )}
      <HubButton
        type="button"
        variant="ghost"
        size="sm"
        icon={<RefreshCw aria-hidden="true" size={14} />}
        onClick={() =>
          void confirm(
            changeFriendLinkRequest(text, messages.people.error, () =>
              rotatePermanentCode(accountId),
            ),
          )
        }
      >
        {text.changeLink}
      </HubButton>
    </div>
  );
}

/**
 * The long invite or link behind a collapsed "Full link" (one wording for the friend QR and the
 * Space and group codes): a copy field and why it is there, said once.
 */
export function FullLinkDisclosure({
  open,
  onOpenChange,
  value,
  label,
}: {
  open: boolean;
  onOpenChange(open: boolean): void;
  value: string;
  label: string;
}) {
  const { messages } = useI18n();
  const text = messages.shortCodes;
  return (
    <HubDisclosure open={open} onOpenChange={onOpenChange} trigger={open ? text.fullInviteHide : text.fullInviteShow}>
      <div data-scope="short-code" data-part="full-link"
        className="hub-has-scope hub-scope-short-code hub-has-part hub-part-full-link"
      >
        <HubCopyField
          value={shareLinkFor(value)}
          label={label}
          copyLabel={text.copyLink}
          copiedLabel={messages.ui.copyField.copied}
          failedLabel={messages.ui.copyField.failed}
          format="middle"
        />
        <p data-scope="short-code" data-part="caption" data-type="caption"
          className="hub-has-scope hub-scope-short-code hub-has-part hub-part-caption"
        >
          {text.fullInviteDetail}
        </p>
      </div>
    </HubDisclosure>
  );
}
