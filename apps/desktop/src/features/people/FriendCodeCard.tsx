import { QrCode, RefreshCw } from "lucide-react";
import { useEffect, useState, type ReactNode } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { NetworkLoader } from "../../shared/network/NetworkLoader";
import { showsNetworkLoader } from "../../shared/network/networkPhase";
import { useNetworkPhase } from "../../shared/network/useNetworkPhase";
import type { ConfirmRequest } from "../../shared/ui/overlay/confirmQueue";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { ShortCodeCard } from "../shortCodes/ShortCodeCard";

import { useFriendCodeMasked } from "./friendCodeMask";
import {
  FRIEND_CODE_REFRESH_MS,
  loadFriendCode,
  refreshFriendCode,
  rotateFriendCode,
  useFriendCode,
} from "./friendCodeStore";
import { PermanentFriendCodeQr } from "./PermanentFriendCodeQr";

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
 * "Your friend code" (plan slice FF1, R-FRIEND-1): the day's short code
 * (`XXXXX-XXXXX`) others type into Add person, with Copy code, Show QR (a
 * dialog with the permanent friend code, `PermanentFriendCodeQr`, which is
 * never typed) and Change code behind its confirmation. Opening People or
 * Home reads it once per account (which also lets Space member cards carry
 * it) once the network runs, and again quietly as its day runs out. While
 * the network starts, and while the code is made, the look's
 * `NetworkLoader` stands in (C27); only a real failure says why, with Try
 * again. `showTitle` false leaves the title to a surrounding panel
 * (Home); `compact` (People's narrow nav) keeps every action on one line,
 * Show QR and Change code as labelled icon buttons. While this device shares
 * its screen (`useFriendCodeMasked`) the code, its actions and an open QR
 * dialog are simply gone, the card keeping its height; only a screen reader
 * hears why (owner 2026-10-03: no caption about it).
 */
export function FriendCodeCard({
  accountId,
  showTitle = true,
  compact = false,
}: {
  accountId: string;
  showTitle?: boolean;
  compact?: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.shortCodes;
  const confirm = useConfirm();
  const entry = useFriendCode(accountId);
  const [qrOpen, setQrOpen] = useState(false);
  const masked = useFriendCodeMasked();
  const changeCode = () =>
    void confirm(
      changeFriendCodeRequest(text, messages.people.error, () => rotateFriendCode(accountId)),
    );

  // The code needs the network: it is asked for once the network runs (again after a failure).
  const network = useNetworkPhase();
  useEffect(() => {
    if (network !== "connecting") void loadFriendCode(accountId);
  }, [accountId, network]);
  useEffect(() => {
    const timer = setInterval(() => void refreshFriendCode(accountId), FRIEND_CODE_REFRESH_MS);
    return () => clearInterval(timer);
  }, [accountId]);

  // A share closes the QR dialog for good: it does not come back by itself when the share ends.
  useEffect(() => {
    if (masked) setQrOpen(false);
  }, [masked]);

  let body: ReactNode;
  if (masked) {
    body = (
      <p data-scope="short-code" data-part="masked"
        className="hub-has-scope hub-scope-short-code hub-has-part hub-part-masked"
      >
        <span className="hub-visually-hidden">{messages.shell.identity.friendCodeHidden}</span>
      </p>
    );
  } else if (
    entry === null ||
    entry.phase === "loading" ||
    (entry.phase === "failed" && showsNetworkLoader(network, entry))
  ) {
    const connecting = network === "connecting";
    body = (
      <div data-scope="short-code" data-part="loading"
        className="hub-has-scope hub-scope-short-code hub-has-part hub-part-loading"
      >
        <NetworkLoader
          label={connecting ? text.connecting : text.friendCodePreparing}
          caption={connecting ? text.connecting : null}
        />
      </div>
    );
  } else if (entry.phase === "failed") {
    body = (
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
          utility={compact ? undefined : (
            <HubIconButton size="sm" label={text.changeCode}
              icon={<RefreshCw aria-hidden="true" size={16} />} onClick={changeCode} />
          )}
          actions={
            compact ? (
              <>
                <HubIconButton
                  size="sm"
                  label={text.showQr}
                  icon={<QrCode aria-hidden="true" size={16} />}
                  onClick={() => setQrOpen(true)}
                />
                <HubIconButton
                  size="sm"
                  label={text.changeCode}
                  icon={<RefreshCw aria-hidden="true" size={16} />}
                  onClick={changeCode}
                />
              </>
            ) : (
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
              </>
            )
          }
        />
        <HubDialog
          open={qrOpen}
          onClose={() => setQrOpen(false)}
          size="sm"
          title={text.friendCodeQrTitle}
          closeLabel={messages.common.close}
        >
          <PermanentFriendCodeQr accountId={accountId} />
        </HubDialog>
      </>
    );
  }

  return (
    <section
      data-scope="friend-code"
      data-part="root"
      data-compact={compact ? "" : undefined}
      aria-label={showTitle ? undefined : text.friendCodeTitle}
      className="hub-has-scope hub-scope-friend-code hub-has-part hub-part-root"
    >
      {showTitle && (
        <h3 data-scope="friend-code" data-part="title" data-type="section-label"
          className="hub-has-scope hub-scope-friend-code hub-has-part hub-part-title"
        >
          {text.friendCodeTitle}
        </h3>
      )}
      {body}
    </section>
  );
}
