import { QrCode, RefreshCw } from "lucide-react";
import { useEffect, useState, type ReactNode } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import type { ConfirmRequest } from "../../shared/ui/overlay/confirmQueue";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubQrFrame } from "../../shared/ui/primitive/HubQrFrame";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { ShortCodeCard } from "../shortCodes/ShortCodeCard";

import { loadFriendCode, rotateFriendCode, useFriendCode } from "./friendCodeStore";

const QR_DIALOG_SIZE = 240;

/**
 * Change code's confirmation (pure): the old code stops working, so anyone
 * who has it needs the new one; `run` changes it and returns the refusal's
 * error code, if any, shown in the dialog in People's words.
 */
export function changeFriendCodeRequest(
  text: MessageCatalog["shortCodes"],
  errorText: (code: string) => string,
  run: () => Promise<string | null>,
): ConfirmRequest {
  return {
    title: text.changeCodeTitle,
    description: text.changeCodeDetail,
    confirmLabel: text.changeCodeConfirm,
    action: async () => {
      const errorCode = await run();
      return errorCode === null ? { ok: true } : { ok: false, message: errorText(errorCode) };
    },
  };
}

/**
 * "Your friend code" in People's nav (plan slice FF1): the personal code
 * (`XXXXX-XXXXX`) others type into Add person, with Copy code, Show QR (a
 * dialog) and Change code behind its confirmation. Opening People reads it
 * once per account (which also lets Space member cards carry it); a failure
 * says why with Try again.
 */
export function FriendCodeCard({ accountId }: { accountId: string }) {
  const { messages } = useI18n();
  const text = messages.shortCodes;
  const confirm = useConfirm();
  const entry = useFriendCode(accountId);
  const [qrOpen, setQrOpen] = useState(false);

  useEffect(() => {
    void loadFriendCode(accountId);
  }, [accountId]);

  let body: ReactNode;
  if (entry === null || entry.phase === "loading") {
    body = (
      <div data-scope="short-code" data-part="loading" role="status" aria-label={text.friendCodePreparing}>
        <HubSkeleton shape="line" width="medium" />
      </div>
    );
  } else if (entry.phase === "failed") {
    body = (
      <div data-scope="short-code" data-part="empty">
        <p data-scope="short-code" data-part="message" role="alert">
          {messages.people.error(entry.errorCode)}
        </p>
        <HubButton
          type="button"
          variant="secondary"
          size="sm"
          icon={<RefreshCw aria-hidden="true" size={14} />}
          onClick={() => void loadFriendCode(accountId, true)}
        >
          {text.friendCodeRetry}
        </HubButton>
      </div>
    );
  } else {
    const code = entry.code;
    body = (
      <>
        <ShortCodeCard
          kind="friend"
          code={code}
          caption={text.friendCodeDetail}
          actions={
            <>
              <HubButton
                type="button"
                variant="quiet"
                size="sm"
                icon={<QrCode aria-hidden="true" size={14} />}
                onClick={() => setQrOpen(true)}
              >
                {text.showQr}
              </HubButton>
              <HubButton
                type="button"
                variant="quiet"
                size="sm"
                icon={<RefreshCw aria-hidden="true" size={14} />}
                onClick={() =>
                  void confirm(
                    changeFriendCodeRequest(text, messages.people.error, () =>
                      rotateFriendCode(accountId),
                    ),
                  )
                }
              >
                {text.changeCode}
              </HubButton>
            </>
          }
        />
        <HubDialog
          open={qrOpen}
          onClose={() => setQrOpen(false)}
          size="sm"
          title={text.friendCodeQrTitle}
          closeLabel={messages.common.close}
        >
          <div data-scope="short-code" data-part="qr-dialog">
            <HubQrFrame value={code} label={text.codeQr(code)} size={QR_DIALOG_SIZE} />
            <p data-scope="short-code" data-part="code" translate="no">
              {code}
            </p>
            <p data-scope="short-code" data-part="caption" data-type="caption">
              {text.friendCodeQrDetail}
            </p>
          </div>
        </HubDialog>
      </>
    );
  }

  return (
    <section data-scope="friend-code" data-part="root">
      <h3 data-scope="friend-code" data-part="title" data-type="section-label">
        {text.friendCodeTitle}
      </h3>
      {body}
    </section>
  );
}
