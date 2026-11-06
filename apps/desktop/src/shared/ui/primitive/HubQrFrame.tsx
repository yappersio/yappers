import { anatomyClass } from "../anatomy";
import { QRCodeSVG } from "qrcode.react";

export interface HubQrFrameProps {
  value: string;
  /** The code's accessible name (design-system 6.42: the code itself is never themed, but still needs one). */
  label: string;
  size?: number;
  className?: string;
}

/** The code's paper: always white under black modules, in every look (the one raw colour plan 6.6 allows here). */
const QR_PAPER = "#ffffff";
const QR_INK = "#000000";

/**
 * Wraps `qrcode.react` (design-system 6.42): always black on white with the
 * standard four-module quiet zone drawn into the code (`marginSize`), inside
 * the look's surface frame (the `root` part, framed by the skin) -- the QR
 * modules themselves are never recoloured or skinned. Error correction M and
 * no centre logo: a one-line `YAPPERS:` code stays a 25x25 version 2 code. The
 * code is one image named by `label`; the SVG carries no `<title>` (a native
 * tooltip).
 */
export function HubQrFrame({ value, label, size = 128, className }: HubQrFrameProps) {
  return (
    <span className={anatomyClass("qr-frame", "root", ["hub-qr-frame", className].filter(Boolean).join(" "))} data-scope="qr-frame" data-part="root">
      <span data-scope="qr-frame" data-part="code" role="img" aria-label={label} style={{ background: QR_PAPER }} className="hub-has-scope hub-scope-qr-frame hub-has-part hub-part-code">
        <QRCodeSVG value={value} size={size} bgColor={QR_PAPER} fgColor={QR_INK} level="M" marginSize={4} aria-hidden="true" />
      </span>
    </span>
  );
}
