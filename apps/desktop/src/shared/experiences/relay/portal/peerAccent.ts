// Relay's peer portal accent (design-system 4.6 "Other transitions"): the
// square identicon snaps onto the conversation header under a lime scan
// line -- the line sweeps under the flying clone as it lands (`scaleX`),
// then the clone settles in stepped glitch offsets. Transform and opacity
// only, created paused; the engine starts them with phase A.

import type { PortalContext } from "../../../theme/themePack";
import { PEER_LAND_AT, PEER_SCAN_MS, PEER_SNAP_KEYS, PEER_SNAP_MS } from "./curves";
import { el, LIME } from "./layers";

export function peerAccent(clone: HTMLElement, ctx: PortalContext): Animation[] {
  const host = clone.parentElement ?? ctx.root;
  const scan = el(ctx.root.ownerDocument, "span", {
    position: "absolute",
    left: "0",
    right: "0",
    bottom: "-3px",
    height: "2px",
    background: LIME,
    transformOrigin: "0 50%",
    transform: "scaleX(0)",
  });
  scan.setAttribute("aria-hidden", "true");
  host.append(scan);
  const line = scan.animate(
    [
      { transform: "scaleX(0)", opacity: 1 },
      { transform: "scaleX(1)", opacity: 1, offset: 0.7 },
      { transform: "scaleX(1)", opacity: 0 },
    ],
    { duration: PEER_SCAN_MS, delay: PEER_LAND_AT, fill: "both" },
  );
  const snap = clone.animate(
    PEER_SNAP_KEYS.map((key) => ({ offset: key.at, transform: key.transform, easing: "steps(1, end)" })),
    { duration: PEER_SNAP_MS, delay: PEER_LAND_AT + PEER_SCAN_MS },
  );
  line.pause();
  snap.pause();
  return [line, snap];
}
