import { Copy, QrCode, RefreshCw } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { loadFriendCode, rotateFriendCode, useFriendCode } from "../features/people/friendCodeStore";
import { useFriendCodeMasked } from "../features/people/friendCodeMask";
import { useI18n } from "../i18n/I18nProvider";
import { useNetworkPhase } from "../shared/network/useNetworkPhase";
import { showsNetworkLoader } from "../shared/network/networkPhase";
import { useConfirm } from "../shared/ui/overlay/useConfirm";
import { HubDialog } from "../shared/ui/overlay/HubDialog";
import { HubButton } from "../shared/ui/primitive/HubButton";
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
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => { alive.current = true; return () => { alive.current = false; if (timer.current) clearTimeout(timer.current); }; }, []);
  useEffect(() => { if (network !== "connecting") void loadFriendCode(accountId); }, [accountId, network]);
  useEffect(() => { if (masked) setQrOpen(false); }, [masked]);
  function current() {
    const load = canonicalStore.getState().loadState;
    return load.kind === "ready" && load.snapshot.account.state === "ready" && load.snapshot.account.accountId === accountId;
  }
  async function copyCode(code: string) {
    if (masked || !current()) return;
    try {
      const written = await writeClipboardText(code);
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
    {masked ? <div className="mobile-home-code-placeholder"><span className="hub-visually-hidden">{messages.shell.identity.friendCodeHidden}</span></div>
      : waiting ? <p className="mobile-home-code-placeholder" role="status">{network === "connecting" ? text.connecting : text.friendCodePreparing}</p>
      : entry?.phase === "failed" ? <><p role="alert">{messages.people.error(entry.errorCode)}</p><HubButton variant="secondary" onClick={() => void loadFriendCode(accountId, true)}>{text.friendCodeRetry}</HubButton></>
      : entry?.phase === "ready" ? <>
        <p className="mobile-home-code-value" translate="no">{entry.code}</p>
        <p className="mobile-home-caption">{text.friendCodeDetail}</p>
        <div className="mobile-home-code-actions">
          <HubButton type="button" variant="secondary" icon={<Copy size={18} />} state={copy === "done" ? "done" : copy === "failed" ? "failed" : "idle"} doneLabel={text.copied} onClick={() => void copyCode(entry.code)}>{text.copyCode}</HubButton>
          <HubButton type="button" variant="secondary" icon={<QrCode size={18} />} onClick={() => setQrOpen(true)}>{text.showQr}</HubButton>
          <HubButton type="button" variant="quiet" icon={<RefreshCw size={18} />} onClick={changeCode}>{text.changeCode}</HubButton>
        </div>
        {copy === "failed" && <p role="alert">{text.copyFailed}</p>}
        <HubDialog open={qrOpen && !masked} onClose={() => setQrOpen(false)} size="sm" title={text.friendCodeQrTitle} closeLabel={messages.common.close}>
          <div className="mobile-home-qr"><HubQrFrame value={entry.code} label={text.codeQr(entry.code)} size={240} /><p translate="no">{entry.code}</p><p>{text.friendCodeQrDetail}</p></div>
        </HubDialog>
      </> : null}
  </section>;
}
