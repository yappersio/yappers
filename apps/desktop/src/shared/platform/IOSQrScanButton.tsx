import { QrCode } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useI18n } from "../../i18n/I18nProvider";
import { classifyScannedQr, type QrScanKind } from "../../mobile/qrScanModel";
import { HubButton } from "../ui/primitive/HubButton";
import { requestAndroidNative } from "./androidNative";
import { isIosRuntime } from "./iosRuntime";

let sequence = 0;
interface ScanReply { text: string | null; cancelled: boolean; error: string | null; }

/** iOS entry beside Android's shared mobile button, without changing the mobile UI owner's files. */
export function IOSQrScanButton({ kind, targetKey, disabled = false, onValue, autoStart = false, primary = false }: {
  kind: QrScanKind; targetKey: string; disabled?: boolean; onValue(value: string): void; autoStart?: boolean; primary?: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.shortCodes;
  const pending = useRef<string | null>(null);
  const current = useRef({ targetKey, disabled, onValue });
  current.current = { targetKey, disabled, onValue };
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    setBusy(false); setError(null);
    return () => {
      const id = pending.current;
      pending.current = null;
      if (id !== null) void requestAndroidNative("qr.cancel", { operationId: id }).catch(() => undefined);
    };
  }, [targetKey, kind]);
  useEffect(() => {
    if (!autoStart || !isIosRuntime() || !window.HubNative) return;
    const frame = requestAnimationFrame(() => void scan());
    return () => cancelAnimationFrame(frame);
  }, [targetKey, kind, autoStart]);
  if (!isIosRuntime()) return null;

  async function scan() {
    if (disabled || pending.current !== null) return;
    const owner = targetKey;
    const operationId = `qr-${Date.now()}-${++sequence}`;
    pending.current = operationId; setBusy(true); setError(null);
    const title = kind === "friend" ? text.scanFriendTitle : kind === "space" ? text.scanSpaceTitle : kind === "join" ? text.scanJoinTitle : text.scanPairTitle;
    try {
      const reply = await requestAndroidNative<ScanReply>("qr.scan", { operationId, title, cancel: messages.common.cancel });
      if (pending.current !== operationId || current.current.targetKey !== owner || current.current.disabled) return;
      if (reply.error) {
        setError(reply.error === "qr_permission_denied" ? text.iosScanPermissionDenied : reply.error === "qr_timeout" ? text.scanTimeout : text.scanUnavailable);
      } else if (!reply.cancelled) {
        const value = typeof reply.text === "string" ? classifyScannedQr(reply.text, kind) : null;
        if (value === null) setError(text.scanUnsupported);
        else current.current.onValue(value);
      }
    } catch {
      if (pending.current === operationId && current.current.targetKey === owner) setError(text.scanUnavailable);
    } finally {
      if (pending.current === operationId) { pending.current = null; setBusy(false); }
    }
  }
  return <div>
    <HubButton type="button" variant={primary ? "primary" : "secondary"} data-qr-primary={primary ? "" : undefined} icon={<QrCode size={18} aria-hidden="true" />} state={Boolean(busy) ? "busy" : "idle"} disabled={disabled} onClick={() => void scan()}>{text.scanQr}</HubButton>
    {error !== null && <p role="alert" data-type="caption">{error}</p>}
  </div>;
}
