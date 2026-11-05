import { Copy, EyeOff, QrCode, RefreshCw } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import {
  FRIEND_CODE_REFRESH_MS,
  friendCodeStore,
  loadFriendCode,
  loadPermanentFriendCode,
  refreshFriendCode,
  rotateFriendCode,
  rotatePermanentCode,
  useFriendCode,
  usePermanentFriendCode,
} from "../features/people/friendCodeStore";
import { friendCodeMasked, useFriendCodeMasked } from "../features/people/friendCodeMask";
import { useI18n } from "../i18n/I18nProvider";
import { useNetworkPhase } from "../shared/network/useNetworkPhase";
import { showsNetworkLoader } from "../shared/network/networkPhase";
import { useConfirm } from "../shared/ui/overlay/useConfirm";
import { HubDialog } from "../shared/ui/overlay/HubDialog";
import { HubButton } from "../shared/ui/primitive/HubButton";
import { HubCopyField } from "../shared/ui/primitive/HubCopyField";
import { HubQrFrame } from "../shared/ui/primitive/HubQrFrame";
import { writeClipboardText } from "../shared/browser/writeClipboardText";
import { announceMessage } from "../shared/ui/primitive/liveAnnouncer";
import { canonicalStore } from "../state/canonical/canonicalStore";

/** Mobile presentation of the existing account-owned friend-code store and confirmation queue. */
export function MobileFriendCode({ accountId }: { accountId: string }) {
  const { messages } = useI18n();
  const text = messages.shortCodes;
  const confirm = useConfirm();
  const entry = useFriendCode(accountId);
  const network = useNetworkPhase();
  const masked = useFriendCodeMasked();
  const [qrOpen, setQrOpen] = useState(false);
  const [copy, setCopy] = useState<"idle" | "done" | "failed">("idle");
  const alive = useRef(true);
  const copyGeneration = useRef(0);
  useEffect(() => { copyGeneration.current++; return () => { copyGeneration.current++; }; }, [accountId]);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => { alive.current = true; return () => { alive.current = false; if (timer.current) clearTimeout(timer.current); }; }, []);
  useEffect(() => { if (network !== "connecting") void loadFriendCode(accountId); }, [accountId, network]);
  useEffect(() => {
    const refresh = setInterval(() => void refreshFriendCode(accountId), FRIEND_CODE_REFRESH_MS);
    return () => clearInterval(refresh);
  }, [accountId]);
  useEffect(() => { if (masked) setQrOpen(false); }, [masked]);
  function current() {
    const load = canonicalStore.getState().loadState;
    return load.kind === "ready" && load.snapshot.account.state === "ready" && load.snapshot.account.accountId === accountId;
  }
  async function copyCode() {
    if (masked || !current()) return;
    const generation = copyGeneration.current;
    try {
      await refreshFriendCode(accountId);
      const fresh = friendCodeStore.getState().entry;
      if (generation !== copyGeneration.current || !alive.current || !current() || friendCodeMasked() || fresh?.accountId !== accountId || fresh.phase !== "ready") return;
      const written = await writeClipboardText(fresh.code);
      if (!alive.current || !current()) return;
      setCopy(written ? "done" : "failed");
      if (written) announceMessage(text.copied);
    } catch { if (alive.current && current()) setCopy("failed"); }
    if (alive.current) { if (timer.current) clearTimeout(timer.current); timer.current = setTimeout(() => setCopy("idle"), 1200); }
  }
  function changeCode() {
    if (masked || !current()) return;
    void confirm({ title: text.changeCodeTitle, description: text.changeCodeDetail, confirmLabel: text.changeCodeConfirm,
      action: async () => {
        if (!current()) return { ok: false, message: messages.people.error("target_unavailable") };
        const error = await rotateFriendCode(accountId);
        return error === null ? { ok: true } : { ok: false, message: messages.people.error(error) };
      } });
  }
  const waiting = entry === null || entry.phase === "loading" || (entry.phase === "failed" && showsNetworkLoader(network, entry));
  return <section className="mobile-home-code" aria-labelledby="mobile-friend-code-title">
    <h2 id="mobile-friend-code-title">{text.friendCodeTitle}</h2>
    {masked ? <p className="mobile-home-code-placeholder mobile-home-caption"><EyeOff aria-hidden="true" size={18} />{messages.shell.identity.friendCodeHidden}</p>
      : waiting ? <p className="mobile-home-code-placeholder" role="status">{network === "connecting" ? text.connecting : text.friendCodePreparing}</p>
      : entry?.phase === "failed" ? <><p role="alert">{messages.people.error(entry.errorCode)}</p><HubButton variant="secondary" onClick={() => void loadFriendCode(accountId, true)}>{text.friendCodeRetry}</HubButton></>
      : entry?.phase === "ready" ? <>
        <p className="mobile-home-code-value" translate="no">{entry.code}</p>
        <p className="mobile-home-caption">{text.friendCodeDetail}</p>
        <div className="mobile-home-code-actions">
          <HubButton type="button" variant="secondary" icon={<Copy size={18} />} state={copy === "done" ? "done" : copy === "failed" ? "failed" : "idle"} doneLabel={text.copied} onClick={() => void copyCode()}>{text.copyCode}</HubButton>
          <HubButton type="button" variant="secondary" icon={<QrCode size={18} />} onClick={() => setQrOpen(true)}>{text.showQr}</HubButton>
          <HubButton type="button" variant="quiet" icon={<RefreshCw size={18} />} onClick={changeCode}>{text.changeCode}</HubButton>
        </div>
        {copy === "failed" && <p role="alert">{text.copyFailed}</p>}
        <HubDialog open={qrOpen && !masked} onClose={() => setQrOpen(false)} size="sm" title={text.friendCodeQrTitle} closeLabel={messages.common.close}>
          <div className="mobile-home-qr"><MobilePermanentFriendCode accountId={accountId} current={current} /></div>
        </HubDialog>
      </> : null}
  </section>;
}

/**
 * The friend QR (R-FRIEND-1): the permanent friend code, never typed, as a QR and a link to copy,
 * with Change link behind its confirmation; read when first shown.
 */
function MobilePermanentFriendCode({ accountId, current }: { accountId: string; current(): boolean }) {
  const { messages } = useI18n();
  const text = messages.shortCodes;
  const confirm = useConfirm();
  const entry = usePermanentFriendCode(accountId);
  useEffect(() => { void loadPermanentFriendCode(accountId); }, [accountId]);
  function changeLink() {
    if (!current()) return;
    void confirm({ title: text.changeLinkTitle, description: text.changeLinkDetail, confirmLabel: text.changeLink,
      action: async () => {
        if (!current()) return { ok: false, message: messages.people.error("target_unavailable") };
        const error = await rotatePermanentCode(accountId);
        return error === null ? { ok: true } : { ok: false, message: messages.people.error(error) };
      } });
  }
  if (entry === null || entry.phase === "loading") return <p role="status">{text.friendCodePreparing}</p>;
  if (entry.phase === "failed") {
    return <><p role="alert">{messages.people.error(entry.errorCode)}</p>
      <HubButton variant="secondary" onClick={() => void loadPermanentFriendCode(accountId, true)}>{text.friendCodeRetry}</HubButton></>;
  }
  return <>
    <HubQrFrame value={entry.code} label={text.friendCodeQrTitle} size={240} />
    <HubCopyField value={entry.code} label={text.friendLinkLabel} copyLabel={messages.ui.copyField.copy}
      copiedLabel={messages.ui.copyField.copied} failedLabel={messages.ui.copyField.failed} format="middle" />
    <p>{text.friendCodeQrDetail}</p>
    <HubButton type="button" variant="quiet" icon={<RefreshCw size={18} />} onClick={changeLink}>{text.changeLink}</HubButton>
  </>;
}
