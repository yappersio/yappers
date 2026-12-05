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
import { useAppLockPhase } from "../features/lock/appLockStore";
import { friendCodeMasked, useFriendCodeMasked } from "../features/people/friendCodeMask";
import { shareLinkFor } from "../features/shortCodes/shortCode";
import { useI18n } from "../i18n/I18nProvider";
import { CodeLoader } from "../shared/network/CodeLoader";
import { useCodeProgress } from "../shared/network/useCodeProgress";
import { useNetworkPhase } from "../shared/network/useNetworkPhase";
import { showsNetworkLoader } from "../shared/network/networkPhase";
import { useConfirm } from "../shared/ui/overlay/useConfirm";
import { HubDialog } from "../shared/ui/overlay/HubDialog";
import { HubButton } from "../shared/ui/primitive/HubButton";
import { HubCopyField } from "../shared/ui/primitive/HubCopyField";
import { HubQrFrame } from "../shared/ui/primitive/HubQrFrame";
import { writeClipboardText } from "../shared/browser/writeClipboardText";
import { toast } from "../shared/ui/overlay/toast";
import { canonicalStore } from "../state/canonical/canonicalStore";
import "./MobileHome.css";

/**
 * The account's day code on the phone: read once the network runs, refreshed as its day runs out,
 * copied fresh (copied or not, a toast says so), changed behind its confirmation. Shared by the
 * Home section, its dialog in the "+" menus and the empty friends list.
 */
export function useMobileFriendCode(accountId: string) {
  const { messages } = useI18n();
  const text = messages.shortCodes;
  const confirm = useConfirm();
  const entry = useFriendCode(accountId);
  const network = useNetworkPhase();
  const masked = useFriendCodeMasked();
  const alive = useRef(true);
  const copyGeneration = useRef(0);
  useEffect(() => { copyGeneration.current++; return () => { copyGeneration.current++; }; }, [accountId]);
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);
  // A locked app asks for no code (`friendCodeStore.ts`); the unlock reads it again.
  const locked = useAppLockPhase() === "locked";
  useEffect(() => {
    if (network !== "connecting" && !locked) void loadFriendCode(accountId);
  }, [accountId, network, locked]);
  useEffect(() => {
    const refresh = setInterval(() => void refreshFriendCode(accountId), FRIEND_CODE_REFRESH_MS);
    return () => clearInterval(refresh);
  }, [accountId]);
  function current() {
    const load = canonicalStore.getState().loadState;
    return load.kind === "ready" && load.snapshot.account.state === "ready" && load.snapshot.account.accountId === accountId;
  }
  async function copyCode() {
    if (masked || !current()) return;
    const generation = copyGeneration.current;
    let written = false;
    try {
      await refreshFriendCode(accountId);
      const fresh = friendCodeStore.getState().entry;
      if (generation !== copyGeneration.current || !alive.current || !current() || friendCodeMasked() || fresh?.accountId !== accountId || fresh.phase !== "ready") return;
      written = await writeClipboardText(fresh.code);
    } catch { written = false; }
    if (!alive.current || !current()) return;
    toast.show(written ? { tone: "positive", title: text.copied, dedupeKey: "friend-code-copied" }
      : { tone: "danger", title: text.copyFailed, dedupeKey: "friend-code-copied" });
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
  return { entry, network, masked, waiting, current, copyCode, changeCode };
}

/** Mobile presentation of the existing account-owned friend-code store; `titled` false leaves the title to a dialog. */
export function MobileFriendCode({ accountId, titled = true }: { accountId: string; titled?: boolean }) {
  const { messages } = useI18n();
  const text = messages.shortCodes;
  const { entry, network, masked, waiting, current, copyCode, changeCode } = useMobileFriendCode(accountId);
  const [qrOpen, setQrOpen] = useState(false);
  const [tries, setTries] = useState(0);
  const step = useCodeProgress(waiting && !masked, network, tries);
  useEffect(() => { if (masked) setQrOpen(false); }, [masked]);
  return <section className="mobile-home-code" aria-labelledby={titled ? "mobile-friend-code-title" : undefined}>
    {titled && <h2 id="mobile-friend-code-title">{text.friendCodeTitle}</h2>}
    {masked ? <p className="mobile-home-code-placeholder mobile-home-caption"><EyeOff aria-hidden="true" size={18} />{messages.shell.identity.friendCodeHidden}</p>
      : waiting ? <div className="mobile-home-code-placeholder"><CodeLoader step={step} onRetry={() => { setTries((n) => n + 1); void loadFriendCode(accountId, true); }} /></div>
      : entry?.phase === "failed" ? <><p role="alert">{messages.people.error(entry.errorCode)}</p><HubButton variant="secondary" onClick={() => void loadFriendCode(accountId, true)}>{text.friendCodeRetry}</HubButton></>
      : entry?.phase === "ready" ? <>
        <p className="mobile-home-code-value" translate="no">{entry.code}</p>
        <p className="mobile-home-caption">{text.friendCodeDetail}</p>
        <div className="mobile-home-code-actions">
          <HubButton type="button" variant="secondary" icon={<Copy size={18} />} onClick={() => void copyCode()}>{text.copyCode}</HubButton>
          <HubButton type="button" variant="secondary" icon={<QrCode size={18} />} onClick={() => setQrOpen(true)}>{text.showQr}</HubButton>
          <HubButton type="button" variant="ghost" icon={<RefreshCw size={18} />} onClick={changeCode}>{text.changeCode}</HubButton>
        </div>
        <HubDialog open={qrOpen && !masked} onClose={() => setQrOpen(false)} size="sm" title={text.friendCodeQrTitle} closeLabel={messages.common.close}>
          <div className="mobile-home-qr"><MobilePermanentFriendCode accountId={accountId} current={current} /></div>
        </HubDialog>
      </> : null}
  </section>;
}

/** "Your friend code" from a phone "+" menu (0.0.1 mobile m10): the Home section in a dialog. */
export function MobileFriendCodeDialog({ accountId, open, onClose }: { accountId: string; open: boolean; onClose(): void }) {
  const { messages } = useI18n();
  return <HubDialog open={open} onClose={onClose} size="sm" mobilePresentation="page" title={messages.shortCodes.friendCodeTitle}
    closeLabel={messages.common.close}>
    <MobileFriendCode accountId={accountId} titled={false} />
  </HubDialog>;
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
  const link = shareLinkFor(entry.code);
  return <>
    <HubQrFrame value={link} label={text.friendCodeQrTitle} size={240} />
    <HubCopyField value={link} label={text.friendLinkLabel} copyLabel={text.copyLink}
      copiedLabel={messages.ui.copyField.copied} failedLabel={messages.ui.copyField.failed} />
    <p>{text.friendCodeQrDetail}</p>
    <HubButton type="button" variant="ghost" icon={<RefreshCw size={18} />} onClick={changeLink}>{text.changeLink}</HubButton>
  </>;
}
