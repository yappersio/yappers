import { QrCode } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useI18n } from "../i18n/I18nProvider";
import { requestAndroidNative } from "../shared/platform/androidNative";
import { isAndroidRuntime } from "../shared/platform/mobileRuntime";
import { HubButton } from "../shared/ui/primitive/HubButton";
import { classifyScannedQr, type QrScanKind } from "./qrScanModel";
import { appliedAppearanceStore } from "../shared/theme/applyAppearance";

let sequence = 0;
interface ScanReply { text: string | null; cancelled: boolean; error: string | null; }

export function MobileQrScanButton({ kind, targetKey, disabled = false, onValue, autoStart = false, primary = false }: {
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
      const operationId = pending.current;
      pending.current = null;
      if (operationId !== null) void requestAndroidNative("qr.cancel", { operationId }).catch(() => undefined);
    };
  }, [targetKey, kind]);
  useEffect(() => {
    if (!autoStart || !isAndroidRuntime() || !window.HubNative) return;
    const frame = requestAnimationFrame(() => void scan());
    return () => cancelAnimationFrame(frame);
  }, [targetKey, kind, autoStart]);
  if (!isAndroidRuntime()) return null;

  async function scan() {
    if (disabled || pending.current !== null) return;
    const owner = targetKey;
    const operationId = `qr-${Date.now()}-${++sequence}`;
    pending.current = operationId; setBusy(true); setError(null);
    const title = kind === "friend" ? text.scanFriendTitle : kind === "space" ? text.scanSpaceTitle : kind === "join" ? text.scanJoinTitle : text.scanPairTitle;
    try {
      const palette = getComputedStyle(document.documentElement);
      const reply = await requestAndroidNative<ScanReply>("qr.scan", { operationId, title, hint: text.scanHint, cancel: messages.common.cancel,
        surface: palette.getPropertyValue("--hub-surface-reading-solid").trim(), text: palette.getPropertyValue("--hub-text-body").trim(),
        lightBars: appliedAppearanceStore.getState().effective.scheme === "light" });
      if (pending.current !== operationId || current.current.targetKey !== owner || current.current.disabled) return;
      if (reply.error) {
        setError(reply.error === "qr_permission_denied" ? text.scanPermissionDenied : reply.error === "qr_timeout" ? text.scanTimeout : text.scanUnavailable);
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
